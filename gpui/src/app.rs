//! The Store's state and what it can be asked to do. `view.rs` draws it.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    error::Error,
    sync::Arc,
    time::Duration,
};

use cosmic::widget::icon;
use cosmic_config::CosmicConfigEntry;
use cosmic_gpui::{CosmicTheme, TextInput, TextInputEvent, rgba_image};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    AppContext as _, AsyncApp, Context, Entity, FocusHandle, PathPromptOptions, RenderImage,
    ScrollHandle, Subscription, WeakEntity, Window, point, px,
};
use tokio::{runtime::Runtime, sync::oneshot, task::JoinHandle};

use crate::app_id::AppId;
use crate::app_info::AppInfo;
use crate::backend::{self, Backend, BackendName, Backends, Package};
use crate::catalog::{self, Apps, Packages};
use crate::config::{AppTheme, Config};
use crate::explore::ExplorePage;
use crate::gstreamer::GStreamerCodec;
use crate::nav::{CategoryIndex, NavPage};
use crate::operation::{
    Operation, OperationKind, RepositoryAdd, RepositoryRemove, RepositoryRemoveError,
};
use crate::results::{CachedExploreResults, SearchResult};
use crate::{fl, preview_cache, screenshot_image};

/// How many results have their first screenshot fetched ahead of being opened.
const PREFETCH: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub enum Panel {
    Operations,
    Repositories,
    Settings,
    ReleaseNotes(usize),
}

#[derive(Debug)]
pub enum Dialog {
    FailedOperation(u64),
    RepositoryAddError(String),
    RepositoryRemove(BackendName, RepositoryRemoveError),
    Uninstall(BackendName, AppId, Arc<AppInfo>),
    Place(AppId),
}

pub struct Selected {
    pub backend_name: BackendName,
    pub id: AppId,
    pub icon: Option<icon::Handle>,
    pub info: Arc<AppInfo>,
    pub screenshots: HashMap<usize, Arc<RenderImage>>,
    pub shown: usize,
    pub gallery: bool,
    pub sources: Vec<Source>,
    pub addons: Vec<(AppId, Arc<AppInfo>)>,
    pub all_addons: bool,
    downloads: Vec<JoinHandle<()>>,
}

/// One place the selected app can come from.
#[derive(Clone, Debug)]
pub struct Source {
    pub backend_name: BackendName,
    pub source_id: String,
    pub label: String,
}

impl Source {
    fn new(backend_name: BackendName, info: &AppInfo, installed: bool) -> Self {
        let name = info.source_name.as_str();
        Self {
            backend_name,
            source_id: info.source_id.clone(),
            label: if installed {
                fl!("source-installed", source = name)
            } else {
                name.to_string()
            },
        }
    }
}

/// A repository offered in the repositories panel.
pub struct Repository {
    pub backend_name: BackendName,
    pub id: String,
    pub name: String,
    /// The file that adds it, for the ones COSMIC recommends.
    pub data: Option<&'static [u8]>,
    pub enabled: bool,
    pub requires: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitCode {
    Success = 0,
    NotFound = 1,
    Error = 2,
    UserAbort = 4,
}

pub struct Codec {
    pub codec: GStreamerCodec,
    /// Rows ticked in the list: those to have installed.
    pub chosen: BTreeSet<usize>,
    pub installing: bool,
    pub searched: bool,
}

enum Event {
    Progress(f32),
    Done(Result<(), Failure>),
}

enum Failure {
    Message(String),
    RepositoryInUse(RepositoryRemoveError),
}

pub struct Store {
    pub runtime: Arc<Runtime>,
    config_handler: Option<cosmic_config::Config>,
    pub config: Config,
    pub locale: String,
    pub focus: FocusHandle,

    pub backends: Backends,
    pub apps: Arc<Apps>,
    index: Arc<CategoryIndex>,
    pub installed: Option<Arc<Packages>>,
    pub updates: Option<Packages>,

    pub page: NavPage,
    pub explore_page: Option<ExplorePage>,
    pub selected: Option<Selected>,
    pub panel: Option<Panel>,
    pub dialogs: VecDeque<Dialog>,
    pub purge_data: bool,
    pub place_in_dock: bool,

    pub search_input: Entity<TextInput>,
    pub search_active: bool,
    pub search_results: Option<(String, Vec<SearchResult>)>,
    pub category_results: Option<(NavPage, Vec<SearchResult>)>,
    pub explore_results: HashMap<ExplorePage, Vec<SearchResult>>,
    pub installed_results: Option<Vec<SearchResult>>,

    pub next_operation: u64,
    pub pending: BTreeMap<u64, (Operation, f32)>,
    pub in_footer: BTreeSet<u64>,
    pub complete: BTreeMap<u64, Operation>,
    pub failed: BTreeMap<u64, (Operation, f32, String)>,
    pub repos_changing: Vec<(BackendName, String, bool)>,
    /// Packages an operation touched, until the lists are read again.
    pub waiting_installed: Vec<(BackendName, String, AppId)>,
    pub waiting_updates: Vec<(BackendName, String, AppId)>,

    pub fetching: bool,
    pub rebuilding: bool,
    rebuild_scheduled: bool,
    explore_generation: u64,
    updating: HashMap<BackendName, u64>,
    pub loading_explore: bool,

    pub codec: Option<Codec>,
    pub active_bundle: Option<String>,
    /// Holds off shutdown and sleep while packages are being changed.
    inhibit: Option<oneshot::Sender<()>>,
    notification: Option<oneshot::Sender<()>>,
    #[cfg(feature = "desktop")]
    session: Option<zbus::Connection>,
    #[cfg(feature = "desktop")]
    gpus: Option<Arc<[cosmic_launch::gpu::Descriptor]>>,

    /// One scroll position for each of: the page, an explore page, search
    /// results and an app.
    pub scroll: [ScrollHandle; 4],
    _subscriptions: Vec<Subscription>,
}

impl Store {
    pub fn new(
        runtime: Arc<Runtime>,
        config_handler: Option<cosmic_config::Config>,
        config: Config,
        request: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| TextInput::new("", cx).keep_text_on_escape());
        let subscriptions = vec![
            cx.subscribe(&search_input, |this: &mut Self, _, event, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submitted => this.search(cx),
            }),
        ];
        let locale = sys_locale::get_locale().unwrap_or_else(|| {
            log::warn!("failed to get system locale, falling back to en-US");
            String::from("en-US")
        });
        let codec = request
            .as_deref()
            .and_then(GStreamerCodec::parse)
            .map(|codec| Codec {
                codec,
                chosen: BTreeSet::new(),
                installing: false,
                searched: false,
            });
        #[cfg(feature = "desktop")]
        let (session, gpus) = runtime.block_on(async {
            let gpus = match zbus::Connection::system().await {
                Ok(conn) => cosmic_launch::gpu::enumerate(&conn)
                    .await
                    .map(|gpus| Arc::from(gpus.collect::<Vec<_>>())),
                Err(_) => None,
            };
            (zbus::Connection::session().await.ok(), gpus)
        });
        let mut this = Self {
            runtime,
            config_handler,
            config,
            locale,
            focus: cx.focus_handle(),
            backends: Backends::new(),
            apps: Arc::default(),
            index: Arc::default(),
            installed: None,
            updates: None,
            page: NavPage::default(),
            explore_page: None,
            selected: None,
            panel: None,
            dialogs: VecDeque::new(),
            purge_data: false,
            place_in_dock: false,
            search_input,
            search_active: false,
            search_results: None,
            category_results: None,
            explore_results: CachedExploreResults::load()
                .map(|cached| cached.to_results())
                .unwrap_or_default(),
            installed_results: None,
            next_operation: 0,
            pending: BTreeMap::new(),
            in_footer: BTreeSet::new(),
            complete: BTreeMap::new(),
            failed: BTreeMap::new(),
            repos_changing: Vec::new(),
            waiting_installed: Vec::new(),
            waiting_updates: Vec::new(),
            fetching: false,
            rebuilding: false,
            rebuild_scheduled: false,
            explore_generation: 0,
            updating: HashMap::new(),
            loading_explore: false,
            codec,
            active_bundle: backend::load_active_bundle_id(),
            inhibit: None,
            notification: None,
            #[cfg(feature = "desktop")]
            session,
            #[cfg(feature = "desktop")]
            gpus,
            scroll: Default::default(),
            _subscriptions: subscriptions,
        };
        if let Some(request) = request
            && this.codec.is_none()
        {
            this.search_for(&request, cx);
        }
        this.load_backends(false, cx);
        this.check_periodically(cx);
        this.download_previews();
        this
    }

    /// Runs `work` off the UI thread, then hands what it made to `done`. A
    /// panic is logged and `done` is not called.
    fn background<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let task = self.runtime.spawn_blocking(work);
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match task.await {
                Ok(value) => {
                    this.update(cx, |this, cx| {
                        done(this, value, cx);
                        cx.notify();
                    })
                    .ok();
                }
                Err(err) => log::error!("background task failed: {err}"),
            },
        )
        .detach();
    }

    fn load_backends(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let (sender, mut backends) = mpsc::unbounded();
        let locale = self.locale.clone();
        self.fetching = true;
        self.runtime.spawn(async move {
            let mut stream = backend::backends(&locale, refresh);
            while let Some(loaded) = stream.next().await {
                if sender.unbounded_send(loaded).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some((name, backend)) = backends.next().await {
                if this
                    .update(cx, |this, cx| this.backend_loaded(name, backend, cx))
                    .is_err()
                {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.fetching = false;
                this.repos_changing.clear();
                this.search_codec(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn backend_loaded(
        &mut self,
        name: BackendName,
        backend: Arc<dyn Backend>,
        cx: &mut Context<Self>,
    ) {
        self.backends.insert(name, backend.clone());
        if let Some(pos) = self.repos_changing.iter().position(|x| x.0 == name) {
            self.repos_changing.remove(pos);
        }
        self.read_installed(name, backend.clone(), cx);
        if self.codec.is_none() {
            self.read_updates(name, backend, cx);
        }
        cx.notify();
    }

    fn read_installed(&self, name: BackendName, backend: Arc<dyn Backend>, cx: &mut Context<Self>) {
        let work = move || match backend.installed() {
            Ok(packages) => packages.into_iter().map(|p| (name, p)).collect(),
            Err(err) => {
                log::error!("failed to list installed: {err}");
                Vec::new()
            }
        };
        self.background(cx, work, move |this, packages: Packages, cx| {
            let mut all = this
                .installed
                .take()
                .map(Arc::unwrap_or_clone)
                .unwrap_or_default();
            catalog::merge(&mut all, name, packages);
            this.installed = Some(Arc::new(all));
            this.waiting_installed.retain(|x| x.0 != name);
            this.schedule_rebuild(cx);
        });
    }

    fn read_updates(
        &mut self,
        name: BackendName,
        backend: Arc<dyn Backend>,
        cx: &mut Context<Self>,
    ) {
        let generation = self.updating.get(&name).map_or(0, |g| g + 1);
        self.updating.insert(name, generation);
        let work = move || match backend.updates() {
            Ok(packages) => packages.into_iter().map(|p| (name, p)).collect(),
            Err(err) => {
                log::error!("failed to list updates: {err}");
                Vec::new()
            }
        };
        self.background(cx, work, move |this, packages: Packages, _| {
            // A newer check is on its way.
            if this.updating.get(&name) != Some(&generation) {
                return;
            }
            this.updating.remove(&name);
            let mut all = this.updates.take().unwrap_or_default();
            catalog::merge(&mut all, name, packages);
            this.updates = Some(all);
            this.waiting_updates.retain(|x| x.0 != name);
        });
    }

    /// Whether anything is still being loaded or changed.
    pub fn busy(&self) -> bool {
        self.fetching
            || self.rebuild_scheduled
            || self.rebuilding
            || self.loading_explore
            || !self.updating.is_empty()
            || !self.pending.is_empty()
            || !self.waiting_installed.is_empty()
            || !self.waiting_updates.is_empty()
    }

    /// Waits a moment, as backends tend to answer together, then rebuilds.
    fn schedule_rebuild(&mut self, cx: &mut Context<Self>) {
        if self.rebuild_scheduled {
            return;
        }
        self.rebuild_scheduled = true;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            this.update(cx, |this, cx| this.rebuild(cx)).ok();
        })
        .detach();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rebuild_scheduled = false;
        self.rebuilding = true;
        let backends = self.backends.clone();
        let installed = self.installed.clone();
        let work = move || catalog::build(&backends, installed.as_deref());
        self.background(cx, work, |this, (apps, index), cx| {
            this.apps = Arc::new(apps);
            this.index = Arc::new(index);
            this.rebuilding = false;
            if let Some(selected) = &this.selected {
                let sources = this.sources_of(selected.backend_name, &selected.id, &selected.info);
                if let Some(selected) = &mut this.selected {
                    selected.sources = sources;
                }
            }
            if this.codec.is_some() {
                this.search_codec(cx);
                return;
            }
            if this.search_active && this.selected.is_none() {
                this.search(cx);
            }
            this.load_category(cx);
            this.load_installed_results(cx);
            this.load_explore(cx);
        });
    }

    fn load_category(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        let Some(categories) = page.categories() else {
            return;
        };
        let (apps, backends, index) =
            (self.apps.clone(), self.backends.clone(), self.index.clone());
        let work = move || catalog::in_categories(&apps, &backends, &index, categories);
        self.background(cx, work, move |this, results, _| {
            if this.page == page {
                prefetch(&results);
                this.category_results = Some((page, results));
            }
        });
    }

    fn load_installed_results(&mut self, cx: &mut Context<Self>) {
        let (apps, backends) = (self.apps.clone(), self.backends.clone());
        let work = move || {
            catalog::matching(&apps, &backends, usize::MAX, |id, _, installed| {
                installed.then_some(if id.is_system() { -1 } else { 0 })
            })
        };
        self.background(cx, work, |this, results, _| {
            this.installed_results = Some(results);
        });
    }

    fn load_explore(&mut self, cx: &mut Context<Self>) {
        self.explore_generation += 1;
        self.loading_explore = true;
        let generation = self.explore_generation;
        let (apps, backends, index) =
            (self.apps.clone(), self.backends.clone(), self.index.clone());
        let work = move || {
            let results: HashMap<_, _> = ExplorePage::all()
                .iter()
                .map(|page| (*page, catalog::explore(*page, &apps, &backends, &index)))
                .collect();
            let cached = CachedExploreResults::from_results(&results, &backends);
            (results, cached)
        };
        self.background(cx, work, move |this, (results, cached), _| {
            if this.explore_generation != generation {
                return;
            }
            this.loading_explore = false;
            for page in results.values() {
                prefetch(page);
            }
            this.explore_results = results;
            rayon::spawn(move || {
                if let Err(why) = cached.save() {
                    log::warn!("failed to save explore cache: {why}");
                }
            });
        });
    }

    /// Opens the search box with `text` in it.
    pub fn search_for(&mut self, text: &str, cx: &mut Context<Self>) {
        self.search_active = true;
        self.search_input
            .update(cx, |input, cx| input.set_text(text, cx));
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let input = self.search_input.read(cx).text().to_string();
        if input.is_empty() {
            self.search_results = None;
            cx.notify();
            return;
        }
        if self.codec.is_some() {
            return;
        }
        let (apps, backends) = (self.apps.clone(), self.backends.clone());
        let query = input.clone();
        let work = move || catalog::search(&query, &apps, &backends);
        self.background(cx, work, move |this, (results, open_single), cx| {
            if this.search_input.read(cx).text() != input {
                return;
            }
            prefetch(&results);
            this.selected_changed(None, cx);
            let single = (open_single && results.len() == 1).then(|| results[0].clone());
            this.search_results = Some((input, results));
            this.reset_scroll(2);
            if let Some(result) = single {
                this.open(&result, cx);
            }
        });
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_active = false;
        self.search_results = None;
        self.search_input.update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    /// In the codec installer, finds what provides the codec once every
    /// backend has answered.
    fn search_codec(&mut self, cx: &mut Context<Self>) {
        if self.fetching || self.rebuild_scheduled || self.rebuilding {
            return;
        }
        let Some(codec) = &self.codec else {
            return;
        };
        if codec.installing {
            return;
        }
        let codec = codec.codec.clone();
        let backends = self.backends.clone();
        let work = move || catalog::codec(&codec, &backends);
        self.background(cx, work, |this, results, _| {
            if results.is_empty() {
                std::process::exit(ExitCode::NotFound as i32);
            }
            let chosen = results
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    this.installed_package(r.backend_name, &r.id, &r.info)
                        .is_some()
                })
                .map(|(i, _)| i)
                .collect();
            if let Some(codec) = &mut this.codec {
                codec.chosen = chosen;
                codec.searched = true;
            }
            this.search_results = Some((String::new(), results));
        });
    }

    pub fn toggle_codec(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(codec) = &mut self.codec
            && !codec.chosen.remove(&row)
        {
            codec.chosen.insert(row);
        }
        cx.notify();
    }

    /// Makes what is installed match what is ticked.
    pub fn install_codecs(&mut self, cx: &mut Context<Self>) {
        let Some((_, results)) = &self.search_results else {
            return;
        };
        let Some(codec) = &self.codec else {
            return;
        };
        let operations: Vec<_> = results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let installed = self
                    .installed_package(r.backend_name, &r.id, &r.info)
                    .is_some();
                (installed != codec.chosen.contains(&i)).then(|| Operation {
                    kind: if installed {
                        OperationKind::Uninstall { purge_data: false }
                    } else {
                        OperationKind::Install
                    },
                    backend_name: r.backend_name,
                    package_ids: vec![r.id.clone()],
                    infos: vec![r.info.clone()],
                })
            })
            .collect();
        if let Some(codec) = &mut self.codec {
            codec.installing = true;
        }
        for operation in operations {
            self.operate(operation, cx);
        }
        cx.notify();
    }

    pub fn installed_package(
        &self,
        backend_name: BackendName,
        id: &AppId,
        info: &AppInfo,
    ) -> Option<&Package> {
        catalog::installed_package(self.installed.as_deref(), backend_name, id, info)
    }

    fn sources_of(&self, backend_name: BackendName, id: &AppId, info: &AppInfo) -> Vec<Source> {
        match self.apps.get(id) {
            Some(entries) => entries
                .iter()
                .map(|e| Source::new(e.backend_name, &e.info, e.installed))
                .collect(),
            None => {
                let installed = self.installed_package(backend_name, id, info).is_some();
                vec![Source::new(backend_name, info, installed)]
            }
        }
    }

    /// Which of the four scroll positions is on screen.
    pub fn scroll_context(&self) -> usize {
        if self.selected.is_some() {
            3
        } else if self.search_results.is_some() {
            2
        } else if self.explore_page.is_some() {
            1
        } else {
            0
        }
    }

    fn reset_scroll(&self, context: usize) {
        self.scroll[context].set_offset(point(px(0.0), px(0.0)));
    }

    /// Replaces the app on screen, dropping what was loaded for the old one.
    fn selected_changed(&mut self, selected: Option<Selected>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.selected, selected) {
            for download in old.downloads {
                download.abort();
            }
            for image in old.screenshots.into_values() {
                cx.drop_image(image, None);
            }
        }
        cx.notify();
    }

    pub fn open(&mut self, result: &SearchResult, cx: &mut Context<Self>) {
        self.select(
            result.backend_name,
            result.id.clone(),
            result.icon_opt.clone(),
            result.info.clone(),
            cx,
        );
    }

    pub fn open_package(
        &mut self,
        backend_name: BackendName,
        package: &Package,
        cx: &mut Context<Self>,
    ) {
        self.select(
            backend_name,
            package.id.clone(),
            Some(package.icon.clone()),
            package.info.clone(),
            cx,
        );
    }

    fn select(
        &mut self,
        backend_name: BackendName,
        id: AppId,
        icon: Option<icon::Handle>,
        info: Arc<AppInfo>,
        cx: &mut Context<Self>,
    ) {
        let selected = Selected {
            sources: self.sources_of(backend_name, &id, &info),
            addons: catalog::addons(&self.backends, backend_name, &id, &info),
            downloads: self.download_screenshots(&id, &info, cx),
            backend_name,
            id,
            icon,
            info,
            screenshots: HashMap::new(),
            shown: 0,
            gallery: false,
            all_addons: false,
        };
        self.selected_changed(Some(selected), cx);
        self.reset_scroll(3);
    }

    /// Fetches and decodes the screenshots of an app off the UI thread.
    fn download_screenshots(
        &self,
        id: &AppId,
        info: &Arc<AppInfo>,
        cx: &mut Context<Self>,
    ) -> Vec<JoinHandle<()>> {
        let (sender, mut decoded) = mpsc::unbounded();
        let downloads = info
            .screenshots
            .iter()
            .enumerate()
            .map(|(index, screenshot)| {
                let sender = sender.clone();
                let url = screenshot.url.clone();
                let version = info.version().to_string();
                self.runtime.spawn(async move {
                    let data = match fetch(&url, &version).await {
                        Ok(data) => data,
                        Err(err) => {
                            log::warn!("failed to fetch screenshot {url}: {err}");
                            return;
                        }
                    };
                    let image = tokio::task::spawn_blocking(move || {
                        screenshot_image::decode_scaled(&data, 1920, 1080)
                    })
                    .await;
                    if let Ok(Some((width, height, rgba))) = image {
                        sender.unbounded_send((index, width, height, rgba)).ok();
                    }
                })
            })
            .collect();
        let id = id.clone();
        let info = info.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some((index, width, height, rgba)) = decoded.next().await {
                let updated = this.update(cx, |this, cx| {
                    if let Some(selected) = &mut this.selected
                        && selected.id == id
                        && selected.info == info
                        && let Some(image) = rgba_image(width, height, &rgba)
                    {
                        selected.screenshots.insert(index, image);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        downloads
    }

    pub fn open_source(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(selected) = &self.selected else {
            return;
        };
        let Some(source) = selected.sources.get(index).cloned() else {
            return;
        };
        let id = selected.id.clone();
        let from_catalogue = self.backends.get(&source.backend_name).and_then(|backend| {
            backend
                .info_caches()
                .iter()
                .filter(|cache| cache.source_id == source.source_id)
                .find_map(|cache| {
                    let info = cache.infos.get(&id)?;
                    Some((cache.icon(info), info.clone()))
                })
        });
        // System packages are in no catalogue, only in the installed list.
        let found = from_catalogue.or_else(|| {
            self.installed.as_deref()?.iter().find_map(|(name, p)| {
                (*name == source.backend_name && p.info.source_id == source.source_id && p.id == id)
                    .then(|| (p.icon.clone(), p.info.clone()))
            })
        });
        if let Some((icon, info)) = found {
            self.select(source.backend_name, id, Some(icon), info, cx);
        }
    }

    pub fn show_screenshot(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(selected) = &mut self.selected {
            let len = selected.info.screenshots.len() as isize;
            if len > 0 {
                selected.shown = (selected.shown as isize + step).rem_euclid(len) as usize;
                cx.notify();
            }
        }
    }

    pub fn set_gallery(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(selected) = &mut self.selected {
            selected.gallery = open && !selected.info.screenshots.is_empty();
            cx.notify();
        }
    }

    pub fn close_app(&mut self, cx: &mut Context<Self>) {
        self.selected_changed(None, cx);
    }

    pub fn open_explore(&mut self, page: Option<ExplorePage>, cx: &mut Context<Self>) {
        self.explore_page = page;
        self.reset_scroll(1);
        cx.notify();
    }

    pub fn navigate(&mut self, page: NavPage, cx: &mut Context<Self>) {
        self.page = page;
        self.explore_page = None;
        self.category_results = None;
        self.selected_changed(None, cx);
        self.clear_search(cx);
        for context in 0..4 {
            self.reset_scroll(context);
        }
        self.load_category(cx);
        if page == NavPage::Updates && self.updates.is_some() {
            self.refresh_packages(cx);
        }
    }

    fn refresh_packages(&mut self, cx: &mut Context<Self>) {
        for (name, backend) in self.backends.clone() {
            self.read_installed(name, backend.clone(), cx);
            self.read_updates(name, backend, cx);
        }
    }

    /// Closes whatever is on top. Returns whether anything was.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selected.as_ref().is_some_and(|s| s.gallery) {
            self.set_gallery(false, cx);
        } else if !self.dialogs.is_empty() {
            self.cancel_dialog(cx);
        } else if self.panel.take().is_some() {
        } else if self.search_active {
            self.clear_search(cx);
        } else if self.selected.is_some() {
            self.close_app(cx);
        } else if self.explore_page.is_some() {
            self.open_explore(None, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    pub fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = (self.panel.as_ref() != Some(&panel)).then_some(panel);
        cx.notify();
    }

    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if !self.pending.is_empty() {
            log::warn!("cannot check for updates, operations are in progress");
        } else if self.updates.take().is_some() {
            self.load_backends(true, cx);
            cx.notify();
        }
    }

    fn check_periodically(&self, cx: &mut Context<Self>) {
        let minutes = self.config.update_check_interval_minutes;
        if minutes == 0 {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(minutes.saturating_mul(60)))
                    .await;
                if this
                    .update(cx, |this, cx| this.check_for_updates(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Fetches queued preview images in the background.
    fn download_previews(&self) {
        self.runtime.spawn(async {
            const SIZE_LIMIT_INTERVAL: usize = 10 * 1024 * 1024;
            let _ = tokio::task::spawn_blocking(|| {
                preview_cache::PREVIEWS.enforce_size_limit();
                preview_cache::ICONS.enforce_size_limit();
            })
            .await;
            let mut since_check = 0;
            loop {
                preview_cache::wait_for_work().await;
                for (url, version) in preview_cache::take_pending() {
                    match fetch(&url, &version).await {
                        Ok(data) => since_check += data.len(),
                        Err(err) => log::debug!("failed to fetch preview {url}: {err}"),
                    }
                }
                if since_check >= SIZE_LIMIT_INTERVAL {
                    preview_cache::PREVIEWS.enforce_size_limit();
                    since_check = 0;
                }
            }
        });
    }

    pub fn set_theme(&mut self, theme: AppTheme, cx: &mut Context<Self>) {
        match &self.config_handler {
            Some(handler) => {
                if let Err(err) = self.config.set_app_theme(handler, theme) {
                    log::warn!("failed to save config: {err}");
                }
            }
            None => self.config.app_theme = theme,
        }
        CosmicTheme::set_mode(self.config.app_theme.mode(), cx);
        cx.notify();
    }

    /// Takes on settings changed by another instance or by hand.
    pub fn reload_config(&mut self, cx: &mut Context<Self>) {
        let Some(handler) = &self.config_handler else {
            return;
        };
        let config = Config::get_entry(handler).unwrap_or_else(|(errors, config)| {
            log::debug!("errors loading config: {errors:?}");
            config
        });
        if config != self.config {
            self.config = config;
            CosmicTheme::set_mode(self.config.app_theme.mode(), cx);
        }
        self.active_bundle = backend::load_active_bundle_id();
        cx.notify();
    }

    pub fn install(
        &mut self,
        backend_name: BackendName,
        id: AppId,
        info: Arc<AppInfo>,
        cx: &mut Context<Self>,
    ) {
        self.package_operation(OperationKind::Install, backend_name, id, info, cx);
    }

    pub fn update_package(
        &mut self,
        backend_name: BackendName,
        id: AppId,
        info: Arc<AppInfo>,
        cx: &mut Context<Self>,
    ) {
        self.package_operation(OperationKind::Update, backend_name, id, info, cx);
    }

    fn package_operation(
        &mut self,
        kind: OperationKind,
        backend_name: BackendName,
        id: AppId,
        info: Arc<AppInfo>,
        cx: &mut Context<Self>,
    ) {
        self.operate(
            Operation {
                kind,
                backend_name,
                package_ids: vec![id],
                infos: vec![info],
            },
            cx,
        );
    }

    pub fn update_all(&mut self, cx: &mut Context<Self>) {
        let mut operations = BTreeMap::new();
        for (backend_name, package) in self.updates.iter().flatten() {
            let operation = operations
                .entry(*backend_name)
                .or_insert_with(|| Operation {
                    kind: OperationKind::Update,
                    backend_name: *backend_name,
                    package_ids: Vec::new(),
                    infos: Vec::new(),
                });
            operation.package_ids.push(package.id.clone());
            operation.infos.push(package.info.clone());
        }
        for operation in operations.into_values() {
            self.operate(operation, cx);
        }
    }

    pub fn add_repositories(
        &mut self,
        backend_name: BackendName,
        adds: Vec<RepositoryAdd>,
        cx: &mut Context<Self>,
    ) {
        self.operate(
            Operation {
                kind: OperationKind::RepositoryAdd(adds),
                backend_name,
                package_ids: Vec::new(),
                infos: Vec::new(),
            },
            cx,
        );
    }

    pub fn remove_repositories(
        &mut self,
        backend_name: BackendName,
        removes: Vec<RepositoryRemove>,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        self.operate(
            Operation {
                kind: OperationKind::RepositoryRemove(removes, force),
                backend_name,
                package_ids: Vec::new(),
                infos: Vec::new(),
            },
            cx,
        );
    }

    fn operate(&mut self, operation: Operation, cx: &mut Context<Self>) {
        match &operation.kind {
            OperationKind::RepositoryAdd(adds) => {
                for add in adds {
                    self.repos_changing
                        .push((operation.backend_name, add.id.clone(), true));
                }
            }
            OperationKind::RepositoryRemove(removes, _) => {
                for remove in removes {
                    self.repos_changing
                        .push((operation.backend_name, remove.id.clone(), false));
                }
            }
            _ => {}
        }
        let id = self.next_operation;
        self.next_operation += 1;
        self.in_footer.insert(id);
        self.pending.insert(id, (operation.clone(), 0.0));
        self.hold_inhibitor();

        let backend = self.backends.get(&operation.backend_name).cloned();
        let (sender, mut events) = mpsc::unbounded();
        self.runtime.spawn_blocking(move || {
            let result = match backend {
                Some(backend) => {
                    let progress = sender.clone();
                    let on_progress = Box::new(move |value| {
                        progress.unbounded_send(Event::Progress(value)).ok();
                    });
                    backend.operation(&operation, on_progress).map_err(failure)
                }
                None => Err(Failure::Message(format!(
                    "backend {:?} not found",
                    operation.backend_name
                ))),
            };
            sender.unbounded_send(Event::Done(result)).ok();
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut done = false;
            while let Some(event) = events.next().await {
                let updated = this.update(cx, |this, cx| match event {
                    Event::Progress(value) => {
                        if let Some((_, progress)) = this.pending.get_mut(&id) {
                            *progress = value / 100.0;
                            cx.notify();
                        }
                    }
                    Event::Done(result) => {
                        done = true;
                        this.finish(id, result, cx);
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
            // The worker went away without answering: it panicked.
            if !done {
                this.update(cx, |this, cx| {
                    let error = Failure::Message("the operation stopped unexpectedly".into());
                    this.finish(id, Err(error), cx);
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn finish(&mut self, id: u64, result: Result<(), Failure>, cx: &mut Context<Self>) {
        let Some((operation, progress)) = self.pending.remove(&id) else {
            return;
        };
        match result {
            Err(Failure::Message(error)) => {
                log::warn!("operation {id} failed: {error}");
                self.failed.insert(id, (operation, progress, error));
                self.dialogs.push_back(Dialog::FailedOperation(id));
            }
            other => {
                if let Err(Failure::RepositoryInUse(error)) = other {
                    self.dialogs
                        .push_back(Dialog::RepositoryRemove(operation.backend_name, error));
                }
                for (package_id, info) in operation.package_ids.iter().zip(&operation.infos) {
                    let waiting = (
                        operation.backend_name,
                        info.source_id.clone(),
                        package_id.clone(),
                    );
                    self.waiting_installed.push(waiting.clone());
                    self.waiting_updates.push(waiting);
                }
                self.complete.insert(id, operation);
            }
        }
        if self.pending.is_empty() {
            self.in_footer.clear();
            self.inhibit = None;
            self.notification = None;
            if cx.windows().is_empty() {
                cx.quit();
            }
            if !self.repos_changing.is_empty() {
                self.load_backends(true, cx);
                cx.notify();
                return;
            }
        }
        self.refresh_packages(cx);
        cx.notify();
    }

    fn hold_inhibitor(&mut self) {
        #[cfg(feature = "logind")]
        if self.inhibit.is_none() {
            let (sender, released) = oneshot::channel();
            self.inhibit = Some(sender);
            self.runtime.spawn(async move {
                let _locks = crate::logind::inhibit().await;
                released.await.ok();
            });
        }
    }

    /// Called when the last window closes while packages are being changed:
    /// the work goes on, and a notification says so.
    pub fn notify_in_background(&mut self) {
        #[cfg(feature = "notify")]
        if self.notification.is_none() {
            let (sender, finished) = oneshot::channel::<()>();
            self.notification = Some(sender);
            let summary = fl!("notification-in-progress");
            std::thread::spawn(move || {
                match notify_rust::Notification::new()
                    .summary(&summary)
                    .auto_icon()
                    .show()
                {
                    Ok(notification) => {
                        finished.blocking_recv().ok();
                        notification.close();
                    }
                    Err(err) => log::warn!("failed to create notification: {err}"),
                }
            });
        }
    }

    pub fn dismiss_footer(&mut self, cx: &mut Context<Self>) {
        self.in_footer.clear();
        cx.notify();
    }

    pub fn show_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.dialogs.push_back(dialog);
        cx.notify();
    }

    pub fn cancel_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialogs.pop_front();
        self.purge_data = false;
        cx.notify();
    }

    pub fn confirm_dialog(&mut self, cx: &mut Context<Self>) {
        let purge_data = std::mem::take(&mut self.purge_data);
        match self.dialogs.pop_front() {
            Some(Dialog::RepositoryRemove(backend_name, error)) => {
                self.remove_repositories(backend_name, error.rms, true, cx);
            }
            Some(Dialog::Uninstall(backend_name, id, info)) => {
                let kind = OperationKind::Uninstall { purge_data };
                self.package_operation(kind, backend_name, id, info, cx);
            }
            Some(Dialog::Place(id)) => self.place_applet(id, cx),
            _ => {}
        }
        cx.notify();
    }

    /// The repositories that can be added or removed.
    pub fn repositories(&self) -> Vec<Repository> {
        let mut repositories = Vec::new();
        if self.backends.contains_key(&BackendName::FlatpakUser) {
            let recommended = |id: &str, name: &str, data: &'static [u8], requires| Repository {
                backend_name: BackendName::FlatpakUser,
                id: id.into(),
                name: name.into(),
                data: Some(data),
                enabled: false,
                requires,
            };
            repositories.push(recommended(
                "flathub",
                "Flathub",
                include_bytes!("../../res/flathub.flatpakrepo"),
                &[],
            ));
            repositories.push(recommended(
                "cosmic",
                "COSMIC Flatpak",
                include_bytes!("../../res/cosmic.flatpakrepo"),
                &["flathub"],
            ));
        }
        for (backend_name, backend) in &self.backends {
            for cache in backend.info_caches() {
                let mut found = false;
                for repository in &mut repositories {
                    if *backend_name == repository.backend_name && cache.source_id == repository.id
                    {
                        repository.enabled = true;
                        found = true;
                    }
                }
                if !found && *backend_name == BackendName::FlatpakUser {
                    repositories.push(Repository {
                        backend_name: *backend_name,
                        id: cache.source_id.clone(),
                        name: cache.source_name.clone(),
                        data: None,
                        enabled: true,
                        requires: &[],
                    });
                }
            }
        }
        repositories
    }

    /// Asks for a `.flatpakrepo` file and adds the repository in it.
    pub fn import_repository(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let path = match paths.await {
                Ok(Ok(Some(mut paths))) => match paths.pop() {
                    Some(path) => path,
                    None => return,
                },
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let message = format!("failed to import repository: {err}");
                    this.update(cx, |this, cx| {
                        this.show_dialog(Dialog::RepositoryAddError(message), cx)
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |this, cx| {
                this.background(
                    cx,
                    move || read_repository(&path),
                    |this, read: Result<RepositoryAdd, String>, cx| match read {
                        Ok(add) => this.add_repositories(BackendName::FlatpakUser, vec![add], cx),
                        Err(err) => this.show_dialog(Dialog::RepositoryAddError(err), cx),
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// Makes a theme bundle the current theme.
    pub fn apply_bundle(&mut self, id: AppId, cx: &mut Context<Self>) {
        let work = move || {
            if let Err(err) = apply_bundle(&id) {
                log::warn!("failed to apply constellation {}: {err}", id.raw());
            }
        };
        self.background(cx, work, |this, (), _| {
            this.active_bundle = backend::load_active_bundle_id();
        });
    }

    /// Starts the app with the desktop file `desktop_id`, handing it the right
    /// to come to the front.
    pub fn launch(&self, desktop_id: String, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "desktop")]
        {
            let Some(session) = self.session.clone() else {
                log::error!("no dbus session connection");
                return;
            };
            let gpus = self.gpus.clone();
            let runtime = self.runtime.clone();
            let app_id = desktop_id.trim_end_matches(".desktop").to_owned();
            let token = cosmic_gpui::activation_token(&app_id, window, cx);
            cx.background_spawn(async move {
                let env = token.await.map_or_else(Vec::new, |token| {
                    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
                        .map(|name| (name.to_owned(), token.clone()))
                        .to_vec()
                });
                runtime.spawn(async move {
                    use freedesktop_desktop_entry as fde;
                    let found = tokio::task::spawn_blocking(move || {
                        let locales = fde::get_languages_from_env();
                        let entries = fde::Iter::new(fde::default_paths())
                            .filter_map(|path| {
                                fde::DesktopEntry::from_path(path, Some(&locales)).ok()
                            })
                            .collect::<Vec<_>>();
                        let id = desktop_id.strip_suffix(".desktop").unwrap_or(&desktop_id);
                        fde::find_app_by_id(&entries, fde::unicase::Ascii::new(id))
                            .filter(|entry| entry.exec().is_some())
                            .cloned()
                            .map(|entry| (entry, locales))
                    })
                    .await;
                    if let Ok(Some((entry, locales))) = found {
                        let exec =
                            cosmic_launch::EntryLauncher::new(Arc::new(entry), Arc::from(locales));
                        _ = cosmic_launch::spawn(
                            &session,
                            &exec,
                            None,
                            gpus.as_deref().unwrap_or_default(),
                            None,
                            env,
                            &[] as &[String],
                        )
                        .await;
                    }
                });
            })
            .detach();
        }
        #[cfg(not(feature = "desktop"))]
        {
            let _ = (window, cx);
            log::error!("cannot open {desktop_id}: built without the desktop feature");
        }
    }

    /// Adds an applet to the panel or the dock and opens its settings.
    fn place_applet(&mut self, id: AppId, _cx: &mut Context<Self>) {
        #[cfg(feature = "wayland")]
        {
            use cosmic_panel_config::CosmicPanelConfig;

            let (panel, settings_page) = if self.place_in_dock {
                ("Dock", "cosmic-settings dock-applet")
            } else {
                ("Panel", "cosmic-settings panel-applet")
            };
            let Ok(helper) = CosmicPanelConfig::cosmic_config(panel) else {
                return;
            };
            let Some(mut config) = CosmicPanelConfig::get_entry(&helper)
                .ok()
                .filter(|config| config.name == panel)
            else {
                return;
            };
            let applet = id.raw().to_owned();
            let present = config.plugins_center.iter().flatten().any(|a| *a == applet)
                || config
                    .plugins_wings
                    .iter()
                    .any(|(start, end)| start.contains(&applet) || end.contains(&applet));
            if !present {
                // The end of the left wing, as the applet settings do it.
                config.plugins_wings.get_or_insert_default().0.push(applet);
                if let Err(err) = config.write_entry(&helper) {
                    log::error!("failed to save applet: {err:?}");
                }
            }
            self.launch_command("com.system76.CosmicSettings", settings_page);
        }
        #[cfg(not(feature = "wayland"))]
        log::error!("cannot place applet {id:?}, not compiled with wayland feature");
    }

    #[cfg(feature = "wayland")]
    fn launch_command(&self, app_id: &str, command: &str) {
        #[cfg(feature = "desktop")]
        {
            let Some(session) = self.session.clone() else {
                log::error!("no dbus session connection");
                return;
            };
            let gpus = self.gpus.clone();
            let exec = cosmic_launch::CustomExecutable::new(app_id.into(), command.into());
            self.runtime.spawn(async move {
                _ = cosmic_launch::spawn(
                    &session,
                    &exec,
                    None,
                    gpus.as_deref().unwrap_or_default(),
                    None,
                    Vec::new(),
                    &[] as &[String],
                )
                .await;
            });
        }
    }

    pub fn open_window_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }
}

fn prefetch(results: &[SearchResult]) {
    for result in results.iter().take(PREFETCH) {
        if let Some(screenshot) = result.info.screenshots.first() {
            preview_cache::queue(&screenshot.url, result.info.version());
        }
    }
}

/// A preview image, from the cache or else from the web.
async fn fetch(url: &str, version: &str) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    if let Some(data) = preview_cache::PREVIEWS.get_cached(url, version) {
        return Ok(data);
    }
    let data = reqwest::get(url)
        .await?
        .error_for_status()?
        .bytes()
        .await?
        .to_vec();
    if let Err(err) = preview_cache::PREVIEWS.save_to_cache(url, version, &data) {
        log::warn!("failed to cache preview {url}: {err}");
    }
    Ok(data)
}

fn failure(err: Box<dyn Error>) -> Failure {
    match err.downcast::<RepositoryRemoveError>() {
        Ok(in_use) => Failure::RepositoryInUse(*in_use),
        Err(err) => Failure::Message(err.to_string()),
    }
}

fn read_repository(path: &std::path::Path) -> Result<RepositoryAdd, String> {
    if path.extension().is_none_or(|e| e != "flatpakrepo") {
        return Err(format!("{path:?} is not a .flatpakrepo file"));
    }
    let id = path
        .file_stem()
        .ok_or_else(|| format!("{path:?} does not have file stem"))?
        .to_string_lossy()
        .into_owned();
    let data = std::fs::read(path).map_err(|err| format!("failed to read {path:?}: {err}"))?;
    Ok(RepositoryAdd { id, data })
}

fn apply_bundle(id: &AppId) -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "constellations")]
    {
        use cosmic_theme::ThemeMode;

        let store = cosmic_theme_bundle_config::Store::new()?;
        let Some(bundle) = store.bundle_by_id(id.raw())? else {
            return Err(format!("failed to find constellation {}", id.raw()).into());
        };
        store.activate(&bundle.slug)?;
        let is_dark = bundle.mode.is_dark();
        let helper = ThemeMode::config()?;
        let mut mode = ThemeMode::get_entry(&helper).unwrap_or_else(|(errors, mode)| {
            log::warn!("failed to load theme mode: {errors:?}");
            mode
        });
        if mode.is_dark != is_dark {
            mode.set_is_dark(&helper, is_dark)?;
        }
        Ok(())
    }
    #[cfg(not(feature = "constellations"))]
    {
        _ = id;
        Err("constellations feature not enabled".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_flatpakrepo_files_are_read_as_repositories() {
        assert!(read_repository(std::path::Path::new("/etc/hostname")).is_err());
        let path = std::env::temp_dir().join("cosmic-store-test.flatpakrepo");
        std::fs::write(&path, b"[Flatpak Repo]\n").unwrap();
        let add = read_repository(&path).unwrap();
        assert_eq!(add.id, "cosmic-store-test");
        assert_eq!(add.data, b"[Flatpak Repo]\n");
    }

    #[test]
    fn a_repository_in_use_is_told_apart_from_other_failures() {
        let in_use = RepositoryRemoveError {
            rms: Vec::new(),
            installed: Vec::new(),
        };
        assert!(matches!(
            failure(Box::new(in_use)),
            Failure::RepositoryInUse(_)
        ));
        assert!(matches!(failure("no".into()), Failure::Message(_)));
    }
}
