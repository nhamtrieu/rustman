//! Source Control: collections saved as files in Git repositories.
//!
//! The sidebar's Source Control mode shows one collection at a time: where its file is, the
//! branch, the uncommitted change with its diff, a commit box, pull / push / fetch, and the
//! commits that touched the file. Linked collections are written to their file on every
//! autosave, and reloaded when the file changes on disk (see `git_sync`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Color32, Id, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::*;
use crate::gitsync::{self, FileState, Op, RepoStatus};
use crate::icons;
use crate::pm::{self, ButtonKind, paint_text};
use crate::theme::{icon_font, mono, pal, regular, semibold, UI_SIZE};

/// How often the panel refreshes the shown repository's status, to catch commits made outside.
const STATUS_EVERY: Duration = Duration::from_secs(5);

/// Where a linked collection's file stands, from the app's side.
#[derive(Default)]
pub(super) struct SyncState {
    /// File contents last written or read by the app.
    last: Option<String>,
    /// The file cannot be read as a collection (merge conflict, bad JSON) or written.
    error: Option<String>,
    /// The file disappeared (a branch without it was checked out).
    missing: bool,
}

pub(super) enum GitDialog {
    /// Save a collection to a file in a folder.
    Link { collection: Uuid, folder: PathBuf, file_name: String, init: bool, exists: bool },
    Clone { url: String, parent: String, busy: bool, error: Option<String> },
    NewBranch { collection: Uuid, name: String },
    AddRemote { collection: Uuid, url: String },
    Discard(Uuid),
    Restore { collection: Uuid, hash: String, subject: String },
    Diff { title: String, text: String },
}

#[derive(Default)]
pub(super) struct GitUi {
    /// Collection shown in the panel.
    pub selected: Option<Uuid>,
    sync: HashMap<Uuid, SyncState>,
    status: HashMap<Uuid, Result<RepoStatus, String>>,
    /// When each status was asked for.
    refreshed: HashMap<Uuid, Instant>,
    /// Status needs refreshing (the file was written, an operation finished).
    stale: HashSet<Uuid>,
    /// Running operation per collection ("Pulling…").
    busy: HashMap<Uuid, &'static str>,
    messages: HashMap<Uuid, String>,
    /// Outcome of the last operation, shown under the commit box.
    result: HashMap<Uuid, Result<String, String>>,
    pub dialog: Option<GitDialog>,
}

/// Answers from git work done off the UI thread.
pub(super) enum GitReply {
    Status { collection: Uuid, status: Result<RepoStatus, String> },
    Op { collection: Uuid, result: Result<String, String>, status: Result<RepoStatus, String> },
    Diff { title: String, result: Result<String, String> },
    Cloned(Result<Vec<PathBuf>, String>),
}

impl RustmanApp {
    fn link_of(&self, collection: Uuid) -> Option<&GitLink> {
        self.ws.git_links.iter().find(|l| l.collection == collection)
    }

    /// Runs `work` on a thread and hands its reply to `git_reply` on the UI thread.
    fn git_spawn(&self, ctx: &egui::Context, work: impl FnOnce() -> GitReply + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Git(work()));
            ctx.request_repaint();
        });
    }

    fn git_refresh(&mut self, collection: Uuid, ctx: &egui::Context) {
        let Some(link) = self.link_of(collection) else { return };
        let path = PathBuf::from(&link.path);
        self.git.refreshed.insert(collection, Instant::now());
        self.git.stale.remove(&collection);
        self.git_spawn(ctx, move || GitReply::Status { collection, status: gitsync::status(&path) });
    }

    /// Dev hook: commits like the Commit button.
    #[cfg(debug_assertions)]
    pub(super) fn git_commit_now(&mut self, collection: Uuid, message: String, ctx: &egui::Context) {
        self.git_op(collection, Op::Commit(message), ctx);
    }

    fn git_op(&mut self, collection: Uuid, op: Op, ctx: &egui::Context) {
        let Some(link) = self.link_of(collection) else { return };
        let path = PathBuf::from(&link.path);
        // The file must hold the latest edits before git looks at it.
        self.git_sync();
        let label = match op {
            Op::Commit(_) => "Committing…",
            Op::Pull => "Pulling…",
            Op::Push => "Pushing…",
            Op::Fetch => "Fetching…",
            Op::Switch(_) | Op::NewBranch(_) => "Switching branch…",
            _ => "Working…",
        };
        self.git.busy.insert(collection, label);
        self.git.result.remove(&collection);
        self.git_spawn(ctx, move || {
            let result = gitsync::run(&path, &op).map_err(|e| format!("{}: {e}", op.label()));
            GitReply::Op { collection, result, status: gitsync::status(&path) }
        });
    }

    pub(super) fn git_reply(&mut self, reply: GitReply) {
        match reply {
            GitReply::Status { collection, status } => {
                self.git.status.insert(collection, status);
            }
            GitReply::Op { collection, result, status } => {
                self.git.busy.remove(&collection);
                if let Ok(msg) = &result {
                    if msg.starts_with('[') || msg.starts_with("Committed") {
                        self.git.messages.remove(&collection);
                    }
                    self.notify(msg.clone());
                }
                self.git.result.insert(collection, result);
                self.git.status.insert(collection, status);
                // A pull, switch, discard or restore may have changed the file.
                self.git_sync();
            }
            GitReply::Diff { title, result } => match result {
                Ok(text) if text.trim().is_empty() => self.notify("No changes"),
                Ok(text) => self.git.dialog = Some(GitDialog::Diff { title, text }),
                Err(e) => self.notify_err(e),
            },
            GitReply::Cloned(result) => {
                let Some(GitDialog::Clone { busy, error, .. }) = &mut self.git.dialog else { return };
                *busy = false;
                match result {
                    Err(e) => *error = Some(e),
                    Ok(files) if files.is_empty() => {
                        self.git.dialog = None;
                        self.notify("Cloned. It has no Rustman collection files yet: save a collection into it with \"Save to a repository folder\"");
                    }
                    Ok(files) => {
                        self.git.dialog = None;
                        let n = files.len();
                        for f in files {
                            self.git_open_file(&f);
                        }
                        self.notify(format!("Cloned and opened {n} collection{}", if n == 1 { "" } else { "s" }));
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Keeping files and collections in step
    // -----------------------------------------------------------------------

    /// Writes changed collections to their files and reloads collections whose file changed.
    /// Called with the workspace autosave, and after git operations.
    pub(super) fn git_sync(&mut self) {
        let mut reloads = Vec::new();
        for link in self.ws.git_links.clone() {
            if self.git.busy.contains_key(&link.collection) {
                continue; // git is working on the file right now
            }
            let Some(c) = self.ws.collection(link.collection) else { continue };
            let desired = gitsync::render(c, link.include_secrets);
            let path = PathBuf::from(&link.path);
            let disk = std::fs::read_to_string(&path).ok();
            let st = self.git.sync.entry(link.collection).or_default();
            let before = (st.error.clone(), st.missing);
            // Anything that changes the file, or what the panel says about it, refreshes the status.
            let mut changed = false;
            match gitsync::decide(st.last.as_deref(), disk.as_deref(), &desired) {
                gitsync::SyncAction::InSync => (st.last, st.error, st.missing) = (Some(desired), None, false),
                gitsync::SyncAction::Write => {
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match std::fs::write(&path, &desired) {
                        Ok(()) => (st.last, st.error, st.missing) = (Some(desired), None, false),
                        Err(e) => st.error = Some(format!("Cannot write {}: {e}", path.display())),
                    }
                    changed = true;
                }
                gitsync::SyncAction::Import(incoming) => {
                    reloads.push((link.collection, *incoming));
                    (st.last, st.error, st.missing) = (disk, None, false);
                    changed = true;
                }
                gitsync::SyncAction::Unreadable(e) => st.error = Some(e),
                gitsync::SyncAction::Missing => st.missing = true,
            }
            changed |= before != (st.error.clone(), st.missing);
            if changed {
                self.git.stale.insert(link.collection);
            }
        }
        for (id, incoming) in reloads {
            self.git_reload(id, incoming);
        }
    }

    /// Replaces a collection with the version read from its file. Secrets left out of the file
    /// come back from the local copy; open tabs without edits show the new version, tabs with
    /// edits keep them.
    fn git_reload(&mut self, id: Uuid, mut incoming: Collection) {
        let Some(idx) = self.ws.collections.iter().position(|c| c.id == id) else { return };
        incoming.id = id;
        gitsync::restore_secrets(&mut incoming, &self.ws.collections[idx]);
        if incoming == self.ws.collections[idx] {
            return;
        }
        let clean: HashSet<Uuid> = self.tabs.iter().filter(|t| t.collection == Some(id) && !t.is_dirty()).map(|t| t.request.id).collect();
        let name = incoming.name.clone();
        self.ws.collections[idx] = incoming;
        for t in self.tabs.iter_mut().filter(|t| clean.contains(&t.request.id)) {
            if let Some(Item::Request(r)) = find_item(&self.ws.collections[idx].items, t.request.id) {
                t.request = r.clone();
            }
        }
        self.relink_tabs();
        self.notify(format!("\"{name}\" was updated from its Git file"));
    }

    /// Links a collection to `path` and writes it there (replacing a file that is there).
    fn git_link(&mut self, collection: Uuid, path: PathBuf) {
        let path_s = path.to_string_lossy().into_owned();
        if let Some(other) = self.ws.git_links.iter().find(|l| l.path == path_s && l.collection != collection) {
            let name = self.ws.collection(other.collection).map(|c| c.name.clone()).unwrap_or_default();
            return self.notify_err(format!("That file already belongs to \"{name}\""));
        }
        self.ws.git_links.retain(|l| l.collection != collection);
        self.ws.git_links.push(GitLink { collection, path: path_s, include_secrets: false });
        // The app's version wins over a file already there.
        let existing = std::fs::read_to_string(&path).ok();
        self.git.sync.insert(collection, SyncState { last: existing, ..Default::default() });
        self.git.status.remove(&collection);
        self.git.selected = Some(collection);
        self.git_sync();
        self.git.stale.insert(collection);
    }

    /// Opens a collection file: a new linked collection, or the existing one with the same id.
    fn git_open_file(&mut self, path: &Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => return self.notify_err(format!("Cannot read {}: {e}", path.display())),
        };
        let incoming = match gitsync::parse(&text) {
            Ok(c) => c,
            Err(e) => return self.notify_err(format!("{}: {e}", path.display())),
        };
        let id = incoming.id;
        let path_s = path.to_string_lossy().into_owned();
        if let Some(other) = self.ws.git_links.iter().find(|l| l.path == path_s).map(|l| l.collection) {
            self.git.selected = Some(other);
            return;
        }
        if self.ws.collection(id).is_some() {
            if self.link_of(id).is_some() {
                // The same collection is already kept in another file: open this one as a copy.
                let mut copy = incoming;
                copy.id = Uuid::new_v4();
                let copy_id = copy.id;
                self.ws.collections.push(copy);
                self.ws.git_links.push(GitLink { collection: copy_id, path: path_s, include_secrets: false });
                self.git.sync.insert(copy_id, SyncState { last: Some(text), ..Default::default() });
                self.git.selected = Some(copy_id);
                return;
            }
            // Link the existing collection; the file's version replaces it.
            self.ws.git_links.push(GitLink { collection: id, path: path_s, include_secrets: false });
            self.git.sync.insert(id, SyncState::default());
            self.git_sync();
        } else {
            self.ws.collections.push(incoming);
            self.ws.git_links.push(GitLink { collection: id, path: path_s, include_secrets: false });
            self.git.sync.insert(id, SyncState { last: Some(text), ..Default::default() });
        }
        self.ws.expanded.insert(id);
        self.git.selected = Some(id);
        self.git.stale.insert(id);
    }

    pub(super) fn git_unlink(&mut self, collection: Uuid) {
        self.ws.git_links.retain(|l| l.collection != collection);
        self.git.sync.remove(&collection);
        self.git.status.remove(&collection);
        self.git.result.remove(&collection);
    }

    /// "Git…" in a collection's menu.
    pub(super) fn open_git_for(&mut self, collection: Uuid) {
        self.sidebar_mode = SidebarMode::Git;
        self.sidebar_visible = true;
        self.git.selected = Some(collection);
    }

    // -----------------------------------------------------------------------
    // Panel
    // -----------------------------------------------------------------------

    pub(super) fn git_panel(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new("SOURCE CONTROL").font(semibold(12.0)).color(p.text));
        });
        ui.add_space(6.0);
        if self.ws.collections.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No collections yet").color(p.text));
                ui.label(RichText::new("Create a collection, or clone a repository that has some.").color(p.text2).font(regular(13.0)));
                ui.add_space(10.0);
                if pm::secondary_button(ui, "Clone a repository…").clicked() {
                    self.git.dialog = Some(clone_dialog());
                }
            });
            self.git_dialogs(&ctx);
            return;
        }
        let selected = self
            .git
            .selected
            .filter(|id| self.ws.collection(*id).is_some())
            .or_else(|| self.ws.git_links.first().map(|l| l.collection))
            .or_else(|| self.ws.collections.first().map(|c| c.id))
            .unwrap_or_default();
        self.git.selected = Some(selected);

        // Collection picker.
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let name = self.ws.collection(selected).map(|c| c.name.clone()).unwrap_or_default();
            let w = ui.available_width() - 12.0;
            egui::ComboBox::from_id_salt("git_collection")
                .selected_text(RichText::new(name).color(p.text))
                .width(w)
                .height(400.0)
                .show_ui(ui, |ui| {
                    for c in &self.ws.collections {
                        let linked = self.ws.git_links.iter().any(|l| l.collection == c.id);
                        let label = if linked { format!("{}  {}", icons::GIT_BRANCH, c.name) } else { c.name.clone() };
                        let mut job = egui::text::LayoutJob::default();
                        if linked {
                            job.append(icons::GIT_BRANCH, 0.0, egui::TextFormat::simple(icon_font(13.0), p.orange));
                            job.append(&format!("  {}", c.name), 0.0, egui::TextFormat::simple(regular(UI_SIZE), p.text));
                        } else {
                            job.append(&label, 0.0, egui::TextFormat::simple(regular(UI_SIZE), p.text));
                        }
                        if ui.selectable_label(c.id == selected, job).clicked() {
                            self.git.selected = Some(c.id);
                        }
                    }
                });
        });
        ui.add_space(8.0);

        egui::ScrollArea::vertical().id_salt("git_scroll").auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.link_of(selected).cloned() {
                    None => self.git_unlinked(ui, selected),
                    Some(link) => self.git_linked(ui, &link, &ctx),
                }
            });
        });
        self.git_dialogs(&ctx);
    }

    fn git_unlinked(&mut self, ui: &mut Ui, collection: Uuid) {
        let p = pal(ui);
        let name = self.ws.collection(collection).map(|c| c.name.clone()).unwrap_or_default();
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(format!("\"{name}\" is only in this workspace.")).color(p.text)).wrap());
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                RichText::new("Save it as a file in a Git repository to version it and share it with your team. Tokens and passwords stay out of the file.")
                    .color(p.text2)
                    .font(regular(13.0)),
            )
            .wrap(),
        );
        ui.add_space(14.0);
        if pm::primary_button(ui, "Save to a repository folder…").clicked()
            && let Some(folder) = rfd::FileDialog::new().set_title("Folder in a Git repository").pick_folder()
        {
            let file_name = gitsync::file_name_for(&name);
            let init = gitsync::repo_root(&folder).is_none();
            let exists = folder.join(&file_name).exists();
            self.git.dialog = Some(GitDialog::Link { collection, folder, file_name, init, exists });
        }
        ui.add_space(18.0);
        pm::hline(ui);
        ui.add_space(12.0);
        ui.label(RichText::new("Collections from a repository").font(semibold(13.0)).color(p.text));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if pm::secondary_button(ui, "Open a collection file…").clicked()
                && let Some(file) = rfd::FileDialog::new().add_filter("Rustman collection", &["json"]).pick_file()
            {
                self.git_open_file(&file);
            }
            if pm::secondary_button(ui, "Clone a repository…").clicked() {
                self.git.dialog = Some(clone_dialog());
            }
        });
    }

    fn git_linked(&mut self, ui: &mut Ui, link: &GitLink, ctx: &egui::Context) {
        let p = pal(ui);
        let id = link.collection;
        let path = PathBuf::from(&link.path);
        let busy = self.git.busy.get(&id).copied();

        // Keep the status fresh while it is shown.
        let due = self.git.refreshed.get(&id).is_none_or(|t| t.elapsed() > STATUS_EVERY);
        if busy.is_none() && (self.git.stale.contains(&id) || due) {
            self.git_refresh(id, ctx);
        }
        ui.ctx().request_repaint_after(STATUS_EVERY);

        // File row with the link's menu.
        let status = self.git.status.get(&id).cloned();
        let (rel, root) = match &status {
            Some(Ok(st)) => (st.rel.clone(), Some(st.root.clone())),
            _ => (path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), None),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            pm::icon(ui, icons::FILE_CODE, 15.0, p.text2);
            let label = ui.add(egui::Label::new(RichText::new(&rel).color(p.text2).font(regular(13.0))).truncate());
            label.on_hover_text(&link.path);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let more = pm::icon_button(ui, icons::DOTS_THREE, 16.0, "More");
                egui::Popup::menu(&more).width(230.0).show(|ui| {
                    if let Some(root) = &root
                        && ui.button("Open repository folder").clicked()
                    {
                        open_folder(root);
                        ui.close();
                    }
                    if ui.button("Copy file path").clicked() {
                        ui.ctx().copy_text(link.path.clone());
                        ui.close();
                    }
                    let mut secrets = link.include_secrets;
                    if ui.checkbox(&mut secrets, "Write secrets into the file").on_hover_text("Tokens, passwords, API keys and client secrets. Off: they stay in this workspace only.").changed() {
                        if let Some(l) = self.ws.git_links.iter_mut().find(|l| l.collection == id) {
                            l.include_secrets = secrets;
                        }
                        self.git_sync();
                    }
                    ui.separator();
                    if ui.button("Add remote…").clicked() {
                        self.git.dialog = Some(GitDialog::AddRemote { collection: id, url: String::new() });
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new("Unlink from repository").color(p.danger)).on_hover_text("The collection stays in the workspace and the file stays in the repository").clicked() {
                        self.git_unlink(id);
                        ui.close();
                    }
                });
            });
        });
        ui.add_space(6.0);

        // Sync problems.
        let sync_err = self.git.sync.get(&id).and_then(|s| s.error.clone());
        let missing = self.git.sync.get(&id).is_some_and(|s| s.missing);
        if missing {
            banner(ui, p.orange, "The collection file is not on this branch. The collection is unchanged here.", |ui| {
                if pm::secondary_button(ui, "Write it here").clicked() {
                    if let Some(s) = self.git.sync.get_mut(&id) {
                        s.last = None;
                        s.missing = false;
                    }
                    self.git_sync();
                }
            });
        }
        if let Some(e) = &sync_err {
            banner(ui, p.danger, e, |_| {});
        }

        let st = match status {
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(RichText::new("Reading the repository…").color(p.text2));
                });
                return;
            }
            Some(Err(e)) => {
                banner(ui, p.danger, &e, |ui| {
                    if e.contains("not inside a Git repository")
                        && let Some(dir) = path.parent()
                        && pm::secondary_button(ui, "Initialize a repository here").clicked()
                    {
                        match gitsync::init(dir) {
                            Ok(()) => {
                                self.git.stale.insert(id);
                                self.notify(format!("Initialized a Git repository in {}", dir.display()));
                            }
                            Err(e) => self.notify_err(e),
                        }
                    }
                });
                return;
            }
            Some(Ok(st)) => st,
        };

        // Branch, remote state, pull / push.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            pm::icon(ui, icons::GIT_BRANCH, 15.0, p.text2);
            let branch = st.branch.clone().unwrap_or_else(|| "(detached HEAD)".into());
            let resp = pm::text_button(ui, None, &branch, true).on_hover_text("Switch or create a branch");
            egui::Popup::menu(&resp).width(240.0).show(|ui| {
                for b in &st.branches {
                    let current = st.branch.as_deref() == Some(b.as_str());
                    if ui.selectable_label(current, b).clicked() && !current {
                        self.git_op(id, Op::Switch(b.clone()), ctx);
                        ui.close();
                    }
                }
                if !st.branches.is_empty() {
                    ui.separator();
                }
                if ui.button("New branch…").clicked() {
                    self.git.dialog = Some(GitDialog::NewBranch { collection: id, name: String::new() });
                    ui.close();
                }
            });
            if st.upstream.is_some() && (st.ahead > 0 || st.behind > 0) {
                ui.label(RichText::new(format!("↑{} ↓{}", st.ahead, st.behind)).color(p.text2).font(regular(12.0)))
                    .on_hover_text(format!("{} commit(s) to push, {} to pull", st.ahead, st.behind));
            }
        });
        ui.add_space(4.0);
        ui.add_enabled_ui(busy.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if st.remotes.is_empty() {
                    ui.label(RichText::new("No remote").color(p.text3).font(regular(13.0)));
                    if pm::text_button(ui, Some(icons::LINK), "Add remote…", false).clicked() {
                        self.git.dialog = Some(GitDialog::AddRemote { collection: id, url: String::new() });
                    }
                } else {
                    let pull = if st.behind > 0 { format!("Pull ({})", st.behind) } else { "Pull".into() };
                    let push = if st.ahead > 0 { format!("Push ({})", st.ahead) } else { "Push".into() };
                    if pm::text_button(ui, Some(icons::DOWNLOAD_SIMPLE), &pull, false).on_hover_text("git pull").clicked() {
                        self.git_op(id, Op::Pull, ctx);
                    }
                    if pm::text_button(ui, Some(icons::UPLOAD_SIMPLE), &push, false).on_hover_text("git push").clicked() {
                        self.git_op(id, Op::Push, ctx);
                    }
                    if pm::text_button(ui, Some(icons::ARROWS_CLOCKWISE), "Fetch", false).on_hover_text("git fetch").clicked() {
                        self.git_op(id, Op::Fetch, ctx);
                    }
                }
            });
        });
        if st.merging {
            ui.add_space(4.0);
            banner(ui, p.orange, "A merge is in progress. Resolve the conflicts in the file, then commit, or abort the merge.", |ui| {
                if pm::secondary_button(ui, "Abort merge").clicked() {
                    self.git_op(id, Op::AbortMerge, ctx);
                }
            });
        }

        // Changes.
        ui.add_space(10.0);
        section_title(ui, "CHANGES");
        if st.file == FileState::Clean {
            ui.label(RichText::new("No uncommitted changes in the collection").color(p.text3).font(regular(13.0)));
        } else {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 4.0, p.row_hover);
            }
            let color = match st.file {
                FileState::Conflict | FileState::Deleted => p.danger,
                FileState::Untracked | FileState::Added => p.green_dot,
                _ => p.orange,
            };
            let name = Path::new(&st.rel).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            paint_text(ui, pos2(rect.left() + 6.0, rect.center().y), &name, regular(13.5), p.text, rect.width() - 110.0);
            ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, st.file.letter(), semibold(13.0), color);
            ui.painter().text(pos2(rect.right() - 24.0, rect.center().y), Align2::RIGHT_CENTER, st.file.label(), regular(12.0), p.text3);
            if resp.on_hover_text("Show the diff").clicked() {
                self.git_show_diff(id, ctx);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if pm::text_button(ui, Some(icons::GIT_DIFF), "Diff", false).clicked() {
                    self.git_show_diff(id, ctx);
                }
                let tracked = !matches!(st.file, FileState::Untracked | FileState::Added);
                if tracked && !st.log.is_empty() && pm::text_button(ui, Some(icons::ARROW_COUNTER_CLOCKWISE), "Discard", false).on_hover_text("Go back to the last commit").clicked() {
                    self.git.dialog = Some(GitDialog::Discard(id));
                }
            });
        }
        if st.other_changes > 0 {
            ui.add(egui::Label::new(RichText::new(format!("{} other changed file(s) in the repository are left alone", st.other_changes)).color(p.text3).font(regular(12.0))).wrap());
        }
        let unsaved = self.tabs.iter().filter(|t| t.collection == Some(id) && t.is_dirty()).count();
        if unsaved > 0 {
            ui.add(
                egui::Label::new(RichText::new(format!("{unsaved} open tab(s) have unsaved edits that are not in the file yet (Ctrl+S)")).color(p.orange).font(regular(12.0)))
                    .wrap(),
            );
        }

        // Commit box.
        ui.add_space(8.0);
        let can_commit = st.file != FileState::Clean || st.merging;
        let message = self.git.messages.entry(id).or_default();
        ui.add(
            egui::TextEdit::multiline(message)
                .id(Id::unique(("git_msg", id)))
                .hint_text("Commit message")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        let message = message.clone();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let enabled = can_commit && busy.is_none() && !message.trim().is_empty();
            let resp = ui.add_enabled_ui(enabled, |ui| pm::primary_button(ui, "Commit")).inner;
            let tip = if !can_commit { "Nothing to commit" } else { "Commit the collection file" };
            if resp.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                self.git_op(id, Op::Commit(message.clone()), ctx);
            }
            if let Some(label) = busy {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new(label).color(p.text2));
            }
        });
        if let Some(Err(e)) = self.git.result.get(&id) {
            ui.add_space(6.0);
            banner(ui, p.danger, e, |_| {});
        }

        // History of the file.
        ui.add_space(14.0);
        section_title(ui, "HISTORY");
        if st.log.is_empty() {
            ui.label(RichText::new("No commits with this collection yet").color(p.text3).font(regular(13.0)));
        }
        for c in &st.log {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 4.0, p.row_hover);
            }
            ui.painter().text(pos2(rect.left() + 10.0, rect.top() + 14.0), Align2::CENTER_CENTER, icons::GIT_COMMIT, icon_font(14.0), p.text3);
            paint_text(ui, pos2(rect.left() + 24.0, rect.top() + 13.0), &c.subject, regular(13.5), p.text, rect.width() - 30.0);
            let meta = format!("{} · {} · {}", c.author, c.when, c.short);
            paint_text(ui, pos2(rect.left() + 24.0, rect.top() + 31.0), &meta, regular(12.0), p.text3, rect.width() - 30.0);
            let resp = resp.on_hover_text(&c.hash);
            resp.context_menu(|ui| {
                if ui.button("Restore this version…").clicked() {
                    self.git.dialog = Some(GitDialog::Restore { collection: id, hash: c.hash.clone(), subject: c.subject.clone() });
                    ui.close();
                }
                if ui.button("Copy commit hash").clicked() {
                    ui.ctx().copy_text(c.hash.clone());
                    ui.close();
                }
            });
        }
    }

    pub(super) fn git_show_diff(&mut self, id: Uuid, ctx: &egui::Context) {
        let Some(link) = self.link_of(id) else { return };
        let path = PathBuf::from(&link.path);
        self.git_sync();
        let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.git_spawn(ctx, move || GitReply::Diff { title, result: gitsync::diff(&path) });
    }

    fn git_dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.git.dialog else { return };
        let modal_id = Id::unique("git_dialog");
        let mut close = false;
        let mut action: Option<DialogAction> = None;
        let empty = VarMap::default();
        match dialog {
            GitDialog::Link { collection, folder, file_name, init, exists } => {
                let (_, x) = pm::modal(ctx, modal_id, "Save to a repository folder", 520.0, |ui| {
                    let p = pal(ui);
                    ui.label(RichText::new("Folder").color(p.text2).font(regular(12.0)));
                    ui.add(egui::Label::new(RichText::new(folder.display().to_string()).font(mono(12.5)).color(p.text)).wrap());
                    ui.add_space(10.0);
                    ui.label(RichText::new("File name").color(p.text2).font(regular(12.0)));
                    pm::input(ui, Id::unique("git_link_file"), file_name, &empty, "collection.rustman.json", ui.available_width());
                    if *exists {
                        ui.label(RichText::new("A file with this name exists: it will be replaced with this collection.").color(p.orange).font(regular(12.0)));
                    }
                    ui.add_space(8.0);
                    if *init {
                        ui.checkbox(init, "This folder is not in a Git repository: initialize one (git init)");
                    } else if gitsync::repo_root(folder).is_none() {
                        ui.checkbox(init, "Initialize a Git repository here");
                    }
                    pm::modal_buttons(ui, |ui| {
                        if pm::modal_button(ui, "Save", ButtonKind::Primary).clicked() {
                            let (collection, folder, init) = (*collection, folder.clone(), *init);
                            let mut name = file_name.trim().to_string();
                            if !name.ends_with(".json") {
                                name.push_str(gitsync::FILE_SUFFIX);
                            }
                            action = Some(Box::new(move |app| {
                                if init && let Err(e) = gitsync::init(&folder) {
                                    return app.notify_err(e);
                                }
                                app.git_link(collection, folder.join(name));
                            }));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::Clone { url, parent, busy, error } => {
                let (_, x) = pm::modal(ctx, modal_id, "Clone a repository", 560.0, |ui| {
                    let p = pal(ui);
                    ui.label(RichText::new("Repository URL").color(p.text2).font(regular(12.0)));
                    pm::input(ui, Id::unique("git_clone_url"), url, &empty, "git@github.com:team/api-collections.git", ui.available_width());
                    ui.add_space(10.0);
                    ui.label(RichText::new("Clone into").color(p.text2).font(regular(12.0)));
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 90.0;
                        pm::input(ui, Id::unique("git_clone_dir"), parent, &empty, "Parent folder", w);
                        if pm::secondary_button(ui, "Browse…").clicked()
                            && let Some(d) = rfd::FileDialog::new().pick_folder()
                        {
                            *parent = d.display().to_string();
                        }
                    });
                    if !url.trim().is_empty() && !parent.trim().is_empty() {
                        let target = Path::new(parent.trim()).join(gitsync::repo_name(url));
                        ui.label(RichText::new(format!("→ {}", target.display())).color(p.text3).font(regular(12.0)));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Uses your git and its SSH keys / credential helper. Collection files (*.rustman.json) in it are opened.").color(p.text3).font(regular(12.0)));
                    if let Some(e) = error {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(e.as_str()).color(p.danger).font(mono(12.0))).wrap().selectable(true));
                    }
                    pm::modal_buttons(ui, |ui| {
                        let ready = !*busy && !url.trim().is_empty() && !parent.trim().is_empty();
                        if ui.add_enabled_ui(ready, |ui| pm::modal_button(ui, if *busy { "Cloning…" } else { "Clone" }, ButtonKind::Primary)).inner.clicked() {
                            *busy = true;
                            *error = None;
                            let (url, dir) = (url.trim().to_string(), Path::new(parent.trim()).join(gitsync::repo_name(url)));
                            action = Some(Box::new(move |app| {
                                let ctx = app.egui_ctx.clone();
                                app.git_spawn(&ctx, move || GitReply::Cloned(gitsync::clone(&url, &dir)));
                            }));
                        }
                        if *busy {
                            ui.add(egui::Spinner::new().size(16.0));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::NewBranch { collection, name } => {
                let (_, x) = pm::modal(ctx, modal_id, "New branch", 420.0, |ui| {
                    let r = pm::input(ui, Id::unique("git_branch_name"), name, &empty, "feature/my-change", ui.available_width());
                    r.request_focus();
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    pm::modal_buttons(ui, |ui| {
                        if pm::modal_button(ui, "Create and switch", ButtonKind::Primary).clicked() || enter {
                            let (c, n) = (*collection, name.clone());
                            action = Some(Box::new(move |app| {
                                let ctx = app.egui_ctx.clone();
                                    app.git_op(c, Op::NewBranch(n), &ctx);
                            }));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::AddRemote { collection, url } => {
                let (_, x) = pm::modal(ctx, modal_id, "Add remote 'origin'", 520.0, |ui| {
                    pm::input(ui, Id::unique("git_remote_url"), url, &empty, "git@github.com:team/api-collections.git", ui.available_width());
                    pm::modal_buttons(ui, |ui| {
                        if pm::modal_button(ui, "Add", ButtonKind::Primary).clicked() {
                            let (c, u) = (*collection, url.clone());
                            action = Some(Box::new(move |app| {
                                let ctx = app.egui_ctx.clone();
                                    app.git_op(c, Op::AddRemote(u), &ctx);
                            }));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::Discard(collection) => {
                let (_, x) = pm::modal(ctx, modal_id, "Discard changes?", 460.0, |ui| {
                    pm::modal_text(ui, "The collection goes back to its last commit. Uncommitted changes to it are lost.");
                    pm::modal_buttons(ui, |ui| {
                        if pm::modal_button(ui, "Discard", ButtonKind::Danger).clicked() {
                            let c = *collection;
                            action = Some(Box::new(move |app| {
                                let ctx = app.egui_ctx.clone();
                                    app.git_op(c, Op::Discard, &ctx);
                            }));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::Restore { collection, hash, subject } => {
                let (_, x) = pm::modal(ctx, modal_id, "Restore this version?", 480.0, |ui| {
                    pm::modal_text(ui, &format!("The collection is replaced with its version from \"{subject}\" ({}). Commit afterwards to keep it.", &hash[..hash.len().min(7)]));
                    pm::modal_buttons(ui, |ui| {
                        if pm::modal_button(ui, "Restore", ButtonKind::Primary).clicked() {
                            let (c, h) = (*collection, hash.clone());
                            action = Some(Box::new(move |app| {
                                let ctx = app.egui_ctx.clone();
                                    app.git_op(c, Op::Restore(h), &ctx);
                            }));
                        }
                        if pm::modal_button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                            close = true;
                        }
                    });
                });
                close |= x;
            }
            GitDialog::Diff { title, text } => {
                let (_, x) = pm::modal(ctx, modal_id, &format!("Changes in {title}"), 860.0, |ui| {
                    diff_view(ui, text);
                });
                close |= x;
            }
        }
        // Clone keeps its dialog open while it runs; everything else closes on its action.
        let keeps_open = matches!(self.git.dialog, Some(GitDialog::Clone { busy: true, .. }));
        if let Some(a) = action {
            if !keeps_open {
                self.git.dialog = None;
            }
            a(self);
        }
        if close {
            self.git.dialog = None;
        }
    }
}

/// What a dialog's button does once the dialog is drawn.
type DialogAction = Box<dyn FnOnce(&mut RustmanApp)>;

fn clone_dialog() -> GitDialog {
    let parent = dirs::document_dir().or_else(dirs::home_dir).map(|d| d.display().to_string()).unwrap_or_default();
    GitDialog::Clone { url: String::new(), parent, busy: false, error: None }
}

fn section_title(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    ui.label(RichText::new(text).font(semibold(11.5)).color(p.text2));
    ui.add_space(4.0);
}

/// A tinted box with a message and optional buttons.
fn banner(ui: &mut Ui, color: Color32, text: &str, buttons: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    egui::Frame::new().fill(color.gamma_multiply(0.14)).stroke(Stroke::new(1.0, color.gamma_multiply(0.5))).corner_radius(4.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).color(p.text).font(regular(12.5))).wrap().selectable(true));
        ui.horizontal_wrapped(buttons);
    });
    ui.add_space(6.0);
}

/// Unified diff with added / removed lines colored.
fn diff_view(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    let font = mono(12.5);
    let green = Color32::from_rgb(0x3f, 0xb9, 0x50);
    let red = Color32::from_rgb(0xf8, 0x51, 0x49);
    egui::ScrollArea::both().max_height(560.0).min_scrolled_height(480.0).auto_shrink([false, true]).show(ui, |ui| {
        let mut job = egui::text::LayoutJob::default();
        for line in text.lines() {
            let (color, bg) = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") {
                (p.text3, Color32::TRANSPARENT)
            } else if line.starts_with('+') {
                (green, green.gamma_multiply(0.12))
            } else if line.starts_with('-') {
                (red, red.gamma_multiply(0.12))
            } else if line.starts_with("@@") {
                (p.accent, Color32::TRANSPARENT)
            } else {
                (p.text2, Color32::TRANSPARENT)
            };
            job.append(&format!("{line}\n"), 0.0, egui::TextFormat { font_id: font.clone(), color, background: bg, ..Default::default() });
        }
        ui.add(egui::Label::new(job).selectable(true).extend());
    });
}

/// Opens a folder in the system file manager.
fn open_folder(dir: &Path) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}
