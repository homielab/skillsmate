//! The state every page shares: the scanned library, what's running, the
//! open page, the confirmation dialog and the toast. Pages read it and call
//! its methods; the shell renders the overlays it holds.

use std::collections::HashSet;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::data::about::{self, Act, WhatsNew};
use crate::data::actions::{self, Confirm};
use crate::data::app::{self, AppUpdate, Bootstrap};
use crate::data::audits::{self, AuditsView};
use crate::data::health;
use crate::data::library::{self, LibraryView, SkillLinks};
use crate::data::self_update::{self, Downloaded, Restart};
use crate::data::skillset;
use crate::data::source::{self, SourceList};
use crate::data::state::{plural, AppState};
use crate::i18n::{self, tr, Choice};
use crate::runtime::run;

/// How long a result toast stays up.
const TOAST: Duration = Duration::from_secs(8);
/// How often to look for skill changes on disk.
const WATCH_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Overview,
    Installed,
    Projects,
    Plugins,
    Visibility,
    Health,
    Audits,
    Discover,
    Official,
    Topics,
    Agents,
    Groups,
    Backups,
    About,
}

pub const NAV: &[(&str, &[(Page, &str)])] = &[
    (
        tk!("Library"),
        &[
            (Page::Overview, tk!("Overview")),
            (Page::Installed, tk!("Installed")),
            (Page::Projects, tk!("Projects")),
            (Page::Plugins, tk!("Plugins")),
            (Page::Visibility, tk!("Visibility")),
            (Page::Health, tk!("Health")),
            (Page::Audits, tk!("Audits")),
        ],
    ),
    (
        tk!("Explore"),
        &[
            (Page::Discover, tk!("Discover")),
            (Page::Official, tk!("Official")),
            (Page::Topics, tk!("Topics")),
        ],
    ),
    (
        tk!("Setup"),
        &[
            (Page::Agents, tk!("Agents")),
            (Page::Groups, tk!("Groups")),
            (Page::Backups, tk!("Backups")),
            (Page::About, tk!("About")),
        ],
    ),
];

/// Every page in sidebar order, with its English name (⌘1–⌘9 follow it).
pub fn pages() -> impl Iterator<Item = (Page, &'static str)> {
    NAV.iter().flat_map(|(_, pages)| pages.iter().copied())
}

pub fn page_label(page: Page) -> &'static str {
    pages()
        .find(|(p, _)| *p == page)
        .map(|(_, l)| tr(l))
        .unwrap_or(t!("Back"))
}

/// A skill on skills.sh to read before installing it.
#[derive(Clone, PartialEq, Eq)]
pub struct PreviewOf {
    pub source: String,
    pub slug: String,
    pub url: String,
    pub official: bool,
}

#[derive(Clone, Default)]
pub struct Toast {
    pub text: SharedString,
    pub busy: bool,
    pub undo: bool,
    pub error: bool,
}

/// Where installing a new version of the app stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateStep {
    Idle,
    Downloading,
    /// Downloaded and checked; installing it restarts the app.
    Ready,
    Installing,
}

pub struct Store {
    pub state: Arc<AppState>,
    pub boot: Bootstrap,

    /// `None` until the first scan finishes.
    pub library: Option<Rc<LibraryView>>,
    /// A scan is running.
    pub loading: bool,
    /// Grows every time the library changes; pages re-read what depends on it.
    pub revision: usize,
    pub checking_updates: bool,
    /// Skills whose "Update" is being prepared, which may check them first.
    pub updating: HashSet<String>,
    /// Skill updates are checked at start (the user turned it on).
    pub auto_check: bool,
    /// That check waits for the first scan.
    auto_check_due: bool,
    pub audits: Option<Rc<AuditsView>>,
    pub checking_audits: bool,
    /// `source/slug` of the skill being downloaded for install, if any.
    pub installing: Option<String>,

    pub page: Page,
    /// Frontmatter name of the skill open in the detail view.
    pub skill: Option<String>,
    /// The skill open in the preview, under the detail view.
    pub preview: Option<PreviewOf>,

    pub dialog: Option<Rc<Confirm>>,
    /// The open "skill files" menu (right click on an installed skill).
    pub skill_menu: Option<Rc<SkillLinks>>,
    /// The chosen entry of the dialog's `places`.
    pub place: usize,
    /// Ids of the agents left out of the dialog's `agents`.
    pub skipped: Vec<String>,
    pub toast: Option<Toast>,
    toast_timer: Option<Task<()>>,
    /// Looks for skill changes on disk while the app runs.
    watcher: Option<Task<()>>,
    polling: bool,
    /// SKILL.md is open in the editor; Escape must not leave the page.
    pub editing: bool,
    /// Asks the Installed page to open its New skill form.
    pub new_skill: bool,
    /// Grows each time a new skill is created, so the form closes.
    pub created: usize,
    /// Asks the Installed page to open its Install from form.
    pub install_from: bool,
    /// The skills found for that form, and whether a search is running.
    pub source: Option<Rc<SourceList>>,
    pub looking: bool,

    pub app_update: AppUpdate,
    pub checking_app: bool,
    /// This copy can install a new version itself.
    pub can_install: bool,
    /// Where installing the new version stands.
    pub update_step: UpdateStep,
    /// The new version, downloaded and checked, until it is installed.
    downloaded: Option<Downloaded>,
    /// New versions are downloaded as soon as they are found.
    pub auto_download: bool,
    /// The version the check at start says nothing about.
    skipped_version: Option<String>,
    /// The user asked to install while the download was still running.
    install_when_ready: bool,
    /// The app checks for its own new version at start.
    pub app_check: bool,
    pub whats_new: WhatsNew,
    /// The language picked on About.
    pub language: Choice,
}

impl Store {
    pub fn new(state: Arc<AppState>) -> Self {
        let boot = app::bootstrap(&state);
        Self {
            state,
            boot,
            library: None,
            loading: false,
            revision: 0,
            checking_updates: false,
            updating: HashSet::new(),
            auto_check: false,
            auto_check_due: false,
            audits: None,
            checking_audits: false,
            installing: None,
            page: Page::Overview,
            skill: None,
            preview: None,
            dialog: None,
            skill_menu: None,
            place: 0,
            skipped: Vec::new(),
            toast: None,
            toast_timer: None,
            watcher: None,
            polling: false,
            editing: false,
            new_skill: false,
            created: 0,
            install_from: false,
            source: None,
            looking: false,
            app_update: AppUpdate::default(),
            checking_app: false,
            can_install: self_update::can_install(),
            update_step: UpdateStep::Idle,
            downloaded: None,
            auto_download: false,
            skipped_version: None,
            install_when_ready: false,
            app_check: true,
            whats_new: WhatsNew::default(),
            language: Choice::System,
        }
    }

    /// Runs `work` on the background runtime with the shared state, then
    /// `done` on the UI thread with its result.
    pub fn spawn<T, F, Fut>(
        &self,
        cx: &mut Context<Self>,
        work: F,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let task = run(work(self.state.clone()));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------ toast

    pub fn show(&mut self, toast: Option<Toast>, cx: &mut Context<Self>) {
        self.toast_timer = None;
        if let Some(t) = &toast {
            if !t.busy {
                self.toast_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TOAST).await;
                    this.update(cx, |this, cx| {
                        this.toast = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        self.toast = toast;
        cx.notify();
    }

    pub fn notify(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show(
            Some(Toast {
                text: text.into(),
                ..Default::default()
            }),
            cx,
        );
    }

    pub fn error(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show(
            Some(Toast {
                text: text.into(),
                error: true,
                ..Default::default()
            }),
            cx,
        );
    }

    fn busy(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show(
            Some(Toast {
                text: text.into(),
                busy: true,
                ..Default::default()
            }),
            cx,
        );
    }

    // ---------------------------------------------------------- library

    fn set_library(&mut self, library: LibraryView) {
        self.library = Some(Rc::new(library));
        self.revision += 1;
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        self.spawn(
            cx,
            |s| async move { library::refresh(&s).await },
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(lib) => {
                        this.set_library(lib);
                        // Audit results describe the previous scan; drop them.
                        this.audits = None;
                    }
                    Err(e) => this.error(e, cx),
                }
                if std::mem::take(&mut this.auto_check_due) && this.library.is_some() {
                    this.run_update_check(true, cx);
                }
                // Use counts arrive later: the first scan reads every transcript.
                this.spawn(
                    cx,
                    |s| async move { library::scan_usage(&s).await },
                    |this, result, _| {
                        if let Ok(Some(lib)) = result {
                            this.set_library(lib);
                        }
                    },
                );
            },
        );
    }

    /// Starts looking for skill changes made outside the app (the CLI, an
    /// agent, an editor) and rescans when there are some.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watcher.is_some() {
            return;
        }
        self.watcher = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(WATCH_EVERY).await;
            if this.update(cx, |this, cx| this.poll_disk(cx)).is_err() {
                break;
            }
        }));
    }

    fn poll_disk(&mut self, cx: &mut Context<Self>) {
        // The app's own changes rescan when they finish; an editor stays put.
        let acting = self.toast.as_ref().is_some_and(|t| t.busy);
        if self.polling || self.loading || acting || self.editing {
            return;
        }
        self.polling = true;
        self.spawn(
            cx,
            |s| async move { library::disk_changed(&s).await },
            |this, changed, cx| {
                this.polling = false;
                if changed == Ok(true) && !this.loading {
                    this.refresh(cx);
                }
            },
        );
    }

    pub fn check_updates(&mut self, cx: &mut Context<Self>) {
        self.run_update_check(false, cx);
    }

    /// `quiet`: the check at start, which only shows what it finds.
    fn run_update_check(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if self.checking_updates {
            return;
        }
        self.checking_updates = true;
        cx.notify();
        self.spawn(
            cx,
            |s| async move { health::check_updates(&s).await },
            move |this, result, cx| {
                this.checking_updates = false;
                match result {
                    Ok(r) => {
                        this.set_library(r.library);
                        if let Some(note) = r.note.filter(|_| !quiet) {
                            this.notify(note, cx);
                        }
                    }
                    Err(_) if quiet => {}
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// At start: checks skills.sh for skill updates when the user turned
    /// that on and today's check hasn't run, once the first scan is in.
    pub fn start_auto_check(&mut self, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            |s| async move { app::start_auto_check(&s).await },
            |this, result, cx| {
                let auto = result.unwrap_or_default();
                this.auto_check = auto.on;
                if !auto.due {
                    return;
                }
                if this.library.is_some() && !this.loading {
                    this.run_update_check(true, cx);
                } else {
                    this.auto_check_due = true;
                }
            },
        );
    }

    /// Turns the check for skill updates at start on or off.
    pub fn set_auto_check(&mut self, on: bool, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            move |s| async move { app::set_auto_check(&s, on).await },
            |this, result, cx| match result {
                Ok(on) => this.auto_check = on,
                Err(e) => this.error(e, cx),
            },
        );
    }

    pub fn check_audits(&mut self, cx: &mut Context<Self>) {
        self.checking_audits = true;
        cx.notify();
        self.spawn(
            cx,
            |s| async move { audits::check_audits(&s).await },
            |this, result, cx| {
                this.checking_audits = false;
                match result {
                    Ok(r) => {
                        if let Some(lib) = &this.library {
                            let mut lib = (**lib).clone();
                            lib.overview = r.overview.clone();
                            this.library = Some(Rc::new(lib));
                        }
                        this.audits = Some(Rc::new(r));
                    }
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    // ------------------------------------------------------- navigation

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.skill = None;
        self.preview = None;
        self.editing = false;
        self.page = page;
        if page == Page::About {
            self.see_whats_new(cx);
        }
        cx.notify();
    }

    pub fn open_skill(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        self.skill = Some(key.into());
        self.editing = false;
        cx.notify();
    }

    pub fn close_skill(&mut self, cx: &mut Context<Self>) {
        self.skill = None;
        self.editing = false;
        cx.notify();
    }

    /// Shows a skill on skills.sh without installing it.
    pub fn open_preview(&mut self, of: PreviewOf, cx: &mut Context<Self>) {
        self.skill = None;
        self.preview = Some(of);
        cx.notify();
    }

    pub fn close_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = None;
        cx.notify();
    }

    pub fn open_url(&mut self, url: &str, cx: &mut Context<Self>) {
        match app::checked_url(url) {
            Ok(url) => cx.open_url(url),
            Err(e) => self.error(e, cx),
        }
    }

    // ------------------------------------------------------ skill files

    /// Opens the menu with a skill's file actions.
    pub fn open_skill_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        self.skill_menu = library::skill_links(&self.state, key).map(Rc::new);
        cx.notify();
    }

    pub fn close_skill_menu(&mut self, cx: &mut Context<Self>) {
        self.skill_menu = None;
        cx.notify();
    }

    /// Opens a skill's SKILL.md in the system's editor for Markdown.
    pub fn open_skill_md(&mut self, links: &SkillLinks, cx: &mut Context<Self>) {
        let path = links.skill_md.clone();
        self.spawn(
            cx,
            |_| async move { app::checked_skill_md(path).await },
            |this, result, cx| match result {
                #[cfg(target_os = "macos")]
                Ok(path) => cx.open_url(&app::file_url(&path)),
                #[cfg(not(target_os = "macos"))]
                Ok(path) => cx.open_with_system(&path),
                Err(e) => this.error(e, cx),
            },
        );
    }

    /// Shows a skill's folder in Finder, Explorer or the file manager.
    pub fn reveal_skill(&mut self, links: &SkillLinks, cx: &mut Context<Self>) {
        cx.reveal_path(&links.folder);
    }

    pub fn copy_skill_path(&mut self, links: &SkillLinks, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(links.path.clone()));
        self.notify(t!("Path copied."), cx);
    }

    pub fn copy_install_command(&mut self, links: &SkillLinks, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(links.command.clone()));
        self.notify(t!("Install command copied."), cx);
    }

    // ---------------------------------------------------------- actions

    /// Opens the dialog for a prepared change. With a dialog already open,
    /// the new one is dropped instead: swapping them would put another
    /// action under a button the user is about to press.
    fn ask(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            let ticket = confirm.ticket;
            self.spawn(
                cx,
                move |s| async move { actions::cancel_pending(&s, ticket).await },
                |_, _, _| {},
            );
            self.error(
                t!(
                    "Answer the open question first. \"{}\" was not started.",
                    confirm.title
                ),
                cx,
            );
            return;
        }
        self.dialog = Some(Rc::new(confirm));
        cx.notify();
    }

    /// Asks the data layer to prepare a change, then asks the user to
    /// confirm it. `None` means there was nothing to ask.
    pub fn act<F, Fut>(&mut self, cx: &mut Context<Self>, prepare: F)
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: Future<Output = Result<Option<Confirm>, String>> + Send + 'static,
    {
        self.spawn(cx, prepare, |this, result, cx| match result {
            Ok(Some(confirm)) => this.ask(confirm, cx),
            Ok(None) => {}
            Err(e) => this.error(e, cx),
        });
    }

    pub fn install(&mut self, source: String, slug: String, cx: &mut Context<Self>) {
        self.installing = Some(format!("{source}/{slug}"));
        self.busy(t!("Getting {} from skills.sh…", slug), cx);
        self.spawn(
            cx,
            |s| async move { actions::prepare_install(&s, source, slug).await },
            |this, result, cx| {
                this.installing = None;
                this.show(None, cx);
                match result {
                    Ok(confirm) => this.ask(confirm, cx),
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    pub fn update_skill(&mut self, key: String, cx: &mut Context<Self>) {
        // One at a time per skill: a second click sends nothing.
        if !self.updating.insert(key.clone()) {
            return;
        }
        cx.notify();
        let asked = key.clone();
        self.spawn(
            cx,
            // Not checked yet: this compares that one skill first.
            |s| async move { actions::prepare_update_checking(&s, key).await },
            move |this, result, cx| {
                this.updating.remove(&asked);
                match result {
                    Ok((ask, library)) => {
                        this.set_library(library);
                        match ask {
                            actions::UpdateAsk::Confirm(confirm) => this.ask(confirm, cx),
                            actions::UpdateAsk::UpToDate(note) => this.notify(note, cx),
                        }
                        cx.notify();
                    }
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// Asks to update every skill with an update that loses nothing.
    /// Opens the New skill form on the Installed page.
    pub fn new_skill(&mut self, cx: &mut Context<Self>) {
        self.go(Page::Installed, cx);
        self.new_skill = true;
        cx.notify();
    }

    /// Opens the Install from form on the Installed page.
    pub fn install_from(&mut self, cx: &mut Context<Self>) {
        self.go(Page::Installed, cx);
        self.install_from = true;
        self.source = None;
        cx.notify();
    }

    /// Finds the skills in a GitHub repo or a folder (`input` as typed).
    pub fn look_source(&mut self, input: String, cx: &mut Context<Self>) {
        if self.looking || input.trim().is_empty() {
            return;
        }
        self.looking = true;
        self.source = None;
        cx.notify();
        self.spawn(
            cx,
            |s| async move { source::look(&s, input).await },
            |this, result, cx| {
                this.looking = false;
                match result {
                    Ok(list) => this.source = Some(Rc::new(list)),
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// Asks for a folder, then finds the skills in it.
    pub fn look_folder(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("Choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.look_source(path.to_string_lossy().into_owned(), cx)
            })
            .ok();
        })
        .detach();
    }

    /// Fetches the chosen skills of the Install from form and asks to
    /// install them.
    pub fn install_found(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.busy(t!("Getting {}…", plural(keys.len(), "skill", "skills")), cx);
        self.spawn(
            cx,
            |s| async move { source::prepare(&s, keys).await },
            |this, result, cx| {
                this.show(None, cx);
                match result {
                    Ok(confirm) => this.ask(confirm, cx),
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// Asks to create a skill from the New skill form.
    pub fn create_skill(
        &mut self,
        name: String,
        description: String,
        body: String,
        cx: &mut Context<Self>,
    ) {
        self.act(cx, |s| async move {
            actions::prepare_create(&s, name, description, body)
                .await
                .map(Some)
        });
    }

    pub fn update_all(&mut self, cx: &mut Context<Self>) {
        self.act(cx, |s| async move {
            actions::prepare_update_all(&s).await.map(Some)
        });
    }

    /// Asks to update several global skills at once.
    pub fn update_many(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.act(cx, |s| async move {
            actions::prepare_update_many(&s, keys).await.map(Some)
        });
    }

    /// Asks to remove several global skills at once.
    pub fn remove_many(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.act(cx, |s| async move {
            actions::prepare_remove_many(&s, keys).await.map(Some)
        });
    }

    /// Asks to list several skills by name only, or to turn them off.
    pub fn turn_down(&mut self, keys: Vec<String>, off: bool, cx: &mut Context<Self>) {
        self.act(cx, move |s| async move {
            actions::prepare_visibility_many(&s, keys, off)
                .await
                .map(Some)
        });
    }

    /// Asks where to save the global skills.sh skills, then saves them.
    pub fn export_set(&mut self, cx: &mut Context<Self>) {
        let Ok(env) = self.state.env() else {
            return;
        };
        let chosen = cx.prompt_for_new_path(env.home(), Some(skillset::EXPORT_NAME));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.spawn(
                    cx,
                    |s| async move { skillset::export_set(&s, path).await },
                    |this, result, cx| match result {
                        Ok(text) => this.notify(text, cx),
                        Err(e) => this.error(e, cx),
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// Asks for a skill set file, then shows what importing it would do.
    pub fn import_set(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("Import").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.busy(t!("Checking the skill set on skills.sh…"), cx);
                this.spawn(
                    cx,
                    |s| async move { skillset::prepare_import(&s, path).await },
                    |this, result, cx| {
                        this.show(None, cx);
                        match result {
                            Ok(confirm) => this.ask(confirm, cx),
                            Err(e) => this.error(e, cx),
                        }
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// Asks to install a global skill into a project too.
    pub fn add_to_project(&mut self, key: String, cx: &mut Context<Self>) {
        self.busy(t!("Getting {} from skills.sh…", key), cx);
        self.spawn(
            cx,
            |s| async move { actions::prepare_add_to_project(&s, key).await },
            |this, result, cx| {
                this.show(None, cx);
                match result {
                    Ok(confirm) => this.ask(confirm, cx),
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// Asks to update a project skill from skills.sh.
    pub fn update_project_skill(&mut self, project: String, name: String, cx: &mut Context<Self>) {
        self.busy(t!("Getting {} from skills.sh…", name), cx);
        self.spawn(
            cx,
            |s| async move { actions::prepare_project_update(&s, project, name).await },
            |this, result, cx| {
                this.show(None, cx);
                match result {
                    Ok(confirm) => this.ask(confirm, cx),
                    Err(e) => this.error(e, cx),
                }
            },
        );
    }

    /// Asks to remove a skill from a project.
    pub fn remove_project_skill(&mut self, project: String, name: String, cx: &mut Context<Self>) {
        self.act(cx, |s| async move {
            actions::prepare_project_remove(&s, project, name)
                .await
                .map(Some)
        });
    }

    pub fn choose_place(&mut self, place: usize, cx: &mut Context<Self>) {
        self.place = place;
        self.skipped.clear();
        cx.notify();
    }

    /// Leaves an agent out of the install being confirmed, or takes it back.
    pub fn toggle_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.skipped.iter().position(|a| a == id) {
            Some(i) => {
                self.skipped.remove(i);
            }
            None => self.skipped.push(id.to_owned()),
        }
        cx.notify();
    }

    /// Asks to give a skill to one more agent, or to take it from one.
    pub fn set_agent(&mut self, key: String, agent: String, add: bool, cx: &mut Context<Self>) {
        self.act(cx, move |s| async move {
            actions::prepare_agent(&s, key, agent, add).await.map(Some)
        });
    }

    pub fn accept_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.dialog.take() else {
            return;
        };
        let place = std::mem::take(&mut self.place);
        let skip = std::mem::take(&mut self.skipped);
        self.busy(confirm.busy.clone(), cx);
        let undo = confirm.undo;
        let creates = confirm.creates;
        let ticket = confirm.ticket;
        self.spawn(
            cx,
            move |s| async move { actions::confirm_pending(&s, ticket, place, skip).await },
            move |this, result, cx| {
                match result {
                    Ok(text) => {
                        if creates {
                            this.created += 1;
                        }
                        this.show(
                            Some(Toast {
                                text: text.into(),
                                undo,
                                ..Default::default()
                            }),
                            cx,
                        )
                    }
                    Err(e) => this.error(e, cx),
                }
                this.refresh(cx);
            },
        );
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.dialog.take() else {
            return;
        };
        let ticket = confirm.ticket;
        self.place = 0;
        self.skipped.clear();
        cx.notify();
        self.spawn(
            cx,
            move |s| async move { actions::cancel_pending(&s, ticket).await },
            |_, _, _| {},
        );
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.busy(t!("Undoing…"), cx);
        self.spawn(
            cx,
            |s| async move { actions::undo(&s).await },
            |this, result, cx| {
                match result {
                    Ok(text) => this.notify(text, cx),
                    // A failed undo keeps its backup: offer it again.
                    Err(e) => {
                        let undo = this.state.lock().actions.last_backup.is_some();
                        this.show(
                            Some(Toast {
                                text: e.into(),
                                error: true,
                                undo,
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                }
                this.refresh(cx);
            },
        );
    }

    /// A change made outside a confirmation (saving SKILL.md): offers Undo
    /// and rescans.
    pub fn changed(&mut self, text: String, cx: &mut Context<Self>) {
        self.show(
            Some(Toast {
                text: text.into(),
                undo: true,
                ..Default::default()
            }),
            cx,
        );
        self.refresh(cx);
    }

    // ------------------------------------------------------- app update

    pub fn check_app(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.checking_app = true;
        cx.notify();
        self.spawn(
            cx,
            move |_| async move { app::check_app_update(manual).await },
            move |this, result, cx| {
                this.checking_app = false;
                match result {
                    // A version the user skipped only shows when they ask.
                    Ok(u) if !manual && this.skipped(&u.version) => {}
                    Ok(u) if !u.status.is_empty() || !u.url.is_empty() => {
                        let found = !u.version.is_empty();
                        this.app_update = u;
                        if found && this.auto_download {
                            this.download_app_update(false, cx);
                        }
                    }
                    Ok(_) => {}
                    Err(_) if manual => {
                        this.app_update = AppUpdate {
                            status: t!("Couldn't check for updates").into(),
                            ..AppUpdate::default()
                        }
                    }
                    Err(_) => {}
                }
            },
        );
    }

    fn skipped(&self, version: &str) -> bool {
        !version.is_empty() && self.skipped_version.as_deref() == Some(version)
    }

    /// Installs the new version and starts it. Downloads it first unless
    /// that is done.
    pub fn install_app_update(&mut self, cx: &mut Context<Self>) {
        if !self.can_install || matches!(self.update_step, UpdateStep::Installing) {
            return;
        }
        // The restart would cut a running skill change in half; its own
        // message stays up, and the button works again when it is done.
        if self.toast.as_ref().is_some_and(|t| t.busy) {
            return;
        }
        // A file fetched for an older offer is not the version shown.
        let ready = self
            .downloaded
            .take()
            .filter(|d| d.version() == self.app_update.version);
        let Some(downloaded) = ready else {
            if self.update_step == UpdateStep::Ready {
                self.update_step = UpdateStep::Idle;
            }
            self.download_app_update(true, cx);
            return;
        };
        self.update_step = UpdateStep::Installing;
        cx.notify();
        self.spawn(
            cx,
            move |_| async move { self_update::install(downloaded).await },
            |this, result, cx| match result {
                Ok(restart) => {
                    if let Restart::File(file) = restart {
                        cx.set_restart_path(file);
                    }
                    cx.restart();
                }
                Err(e) => {
                    this.update_step = UpdateStep::Idle;
                    this.error(e, cx);
                }
            },
        );
    }

    /// Downloads the new version; `then_install` goes on to install it.
    fn download_app_update(&mut self, then_install: bool, cx: &mut Context<Self>) {
        if !self.can_install || self.update_step != UpdateStep::Idle {
            // A download in the background is running: install when it ends.
            self.install_when_ready |= then_install;
            return;
        }
        self.update_step = UpdateStep::Downloading;
        self.install_when_ready = then_install;
        cx.notify();
        self.spawn(
            cx,
            |_| async move { self_update::download().await },
            |this, result, cx| match result {
                // "Later", "Skip" or a newer offer came first: not kept.
                Ok(d) if d.version() != this.app_update.version => {
                    this.update_step = UpdateStep::Idle;
                    this.install_when_ready = false;
                }
                Ok(downloaded) => {
                    this.downloaded = Some(downloaded);
                    this.update_step = UpdateStep::Ready;
                    if std::mem::take(&mut this.install_when_ready) {
                        this.install_app_update(cx);
                    }
                }
                Err(e) => {
                    this.update_step = UpdateStep::Idle;
                    // Only someone who asked hears that it failed.
                    if std::mem::take(&mut this.install_when_ready) {
                        this.error(e, cx);
                    }
                }
            },
        );
    }

    /// "Skip this version": the check at start stops telling about it.
    pub fn skip_app_update(&mut self, cx: &mut Context<Self>) {
        if self.update_step == UpdateStep::Installing {
            return;
        }
        let version = std::mem::take(&mut self.app_update).version;
        self.forget_app_update();
        if version.is_empty() {
            return;
        }
        self.spawn(
            cx,
            move |s| async move { about::skip_version(&s, version).await },
            |this, result, cx| match result {
                Ok(version) => this.skipped_version = Some(version),
                Err(e) => this.error(e, cx),
            },
        );
    }

    /// "Later": nothing more about it until the next check.
    pub fn later_app_update(&mut self, cx: &mut Context<Self>) {
        if self.update_step == UpdateStep::Installing {
            return;
        }
        self.forget_app_update();
        cx.notify();
    }

    fn forget_app_update(&mut self) {
        self.app_update = AppUpdate::default();
        self.downloaded = None;
        self.install_when_ready = false;
        if self.update_step == UpdateStep::Ready {
            self.update_step = UpdateStep::Idle;
        }
    }

    pub fn set_auto_download(&mut self, on: bool, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            move |s| async move { about::set_auto_download(&s, on).await },
            |this, result, cx| match result {
                Ok(on) => {
                    this.auto_download = on;
                    if on && !this.app_update.version.is_empty() {
                        this.download_app_update(false, cx);
                    }
                }
                Err(e) => this.error(e, cx),
            },
        );
    }

    // ------------------------------------------------------------ about

    /// At start: what is new since the user last looked, and the app's own
    /// update check when it is due.
    pub fn start_about(&mut self, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            |s| async move { about::language(&s).await },
            |this, result, cx| this.use_language(result.unwrap_or(this.language), cx),
        );
        self.load_whats_new(cx);
        self.spawn(
            cx,
            |s| async move { about::start_app_check(&s).await },
            |this, result, cx| {
                let check = result.unwrap_or_default();
                this.app_check = check.on;
                this.auto_download = check.auto_download;
                this.skipped_version = check.skipped;
                if check.due && this.boot.can_check_app_update {
                    this.check_app(false, cx);
                }
            },
        );
    }

    /// The language row of About.
    pub fn set_language(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            move |s| async move { about::set_language(&s, choice).await },
            |this, result, cx| match result {
                Ok(choice) => this.use_language(choice, cx),
                Err(e) => this.error(e, cx),
            },
        );
    }

    /// Switches the app to `choice`. Everything `data` built is in the old
    /// language, so it is built again; the shell drops its pages.
    fn use_language(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.language = choice;
        let lang = choice.lang();
        if lang == i18n::lang() {
            return;
        }
        i18n::set_lang(lang);
        super::app_menus(cx);
        self.forget_app_update();
        self.toast = None;
        self.load_whats_new(cx);
        self.refresh(cx);
    }

    fn load_whats_new(&mut self, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            |s| async move { about::whats_new(&s).await },
            |this, result, cx| {
                this.whats_new = result.unwrap_or_default();
                if this.page == Page::About {
                    this.see_whats_new(cx);
                }
            },
        );
    }

    /// The About page was opened: its What's New badge goes.
    fn see_whats_new(&mut self, cx: &mut Context<Self>) {
        if !self.whats_new.unseen {
            return;
        }
        self.whats_new.unseen = false;
        self.spawn(
            cx,
            |s| async move { about::mark_seen(&s).await },
            |_, _, _| {},
        );
    }

    pub fn set_app_check(&mut self, on: bool, cx: &mut Context<Self>) {
        self.spawn(
            cx,
            move |s| async move { about::set_app_check(&s, on).await },
            |this, result, cx| match result {
                Ok(on) => this.app_check = on,
                Err(e) => this.error(e, cx),
            },
        );
    }

    /// A row of the About page. Its links are the app's own, fixed ones.
    pub fn about(&mut self, act: Act, cx: &mut Context<Self>) {
        match act {
            Act::CheckUpdate => self.check_app(true, cx),
            Act::Share => {
                cx.write_to_clipboard(ClipboardItem::new_string(about::share_text()));
                self.notify(t!("Copied. Paste it wherever you want to share it."), cx);
            }
            _ => {
                let Some(url) = about::url(act) else { return };
                cx.open_url(&url);
                if act == Act::Feedback {
                    // For when no mail app is set up.
                    cx.write_to_clipboard(ClipboardItem::new_string(about::FEEDBACK.to_owned()));
                    self.notify(t!("{} copied.", about::FEEDBACK), cx);
                }
            }
        }
    }

    pub fn open_changelog(&mut self, cx: &mut Context<Self>) {
        cx.open_url(&about::changelog_url());
    }

    pub fn copy_version(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(t!(
            "SkillsMate {}",
            about::VERSION
        )));
        self.notify(t!("Version copied."), cx);
    }

    /// Sidebar badge of a page, "" for none.
    pub fn badge(&self, page: Page) -> String {
        if page == Page::About {
            return if self.whats_new.unseen { t!("New") } else { "" }.to_owned();
        }
        let Some(lib) = &self.library else {
            return String::new();
        };
        let n = |v: usize| if v > 0 { v.to_string() } else { String::new() };
        match page {
            Page::Installed => n(lib.skills.len()),
            Page::Projects => n(lib.projects.badge),
            Page::Plugins => n(lib.plugins.badge),
            Page::Visibility if lib.listing.badge > 0 => t!("{} over", lib.listing.badge),
            Page::Health => n(lib.health.badge),
            Page::Audits => match &self.audits {
                Some(a) if a.flagged > 0 => t!("{} flagged", a.flagged),
                _ => String::new(),
            },
            Page::Agents => n(lib.detected_agents),
            _ => String::new(),
        }
    }
}
