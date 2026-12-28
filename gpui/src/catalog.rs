//! Everything that can be worked out from the backends without a window: what
//! apps there are, which are installed, and what a search finds. Ported from
//! the libcosmic app's `main.rs`.

use std::{
    cmp,
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

use rayon::prelude::*;

use crate::app_id::AppId;
use crate::app_info::{AppInfo, AppKind, AppProvide};
use crate::backend::{Backend, BackendName, Backends, Package};
use crate::editors_choice::EDITORS_CHOICE;
use crate::explore::ExplorePage;
use crate::gstreamer::GStreamerCodec;
use crate::localize::LANGUAGE_SORTER;
use crate::nav::{Category, CategoryIndex};
use crate::priority::priority;
use crate::results::{MAX_RESULTS, SearchResult};

#[derive(Debug)]
pub struct AppEntry {
    pub backend_name: BackendName,
    pub info: Arc<AppInfo>,
    pub installed: bool,
}

pub type Apps = HashMap<AppId, Vec<AppEntry>>;

/// Installed or updatable packages, with the backend each came from.
pub type Packages = Vec<(BackendName, Package)>;

/// Puts the icons of the first `limit` results in place.
fn load_icons(results: &mut [SearchResult], backends: &Backends, limit: usize) {
    for result in results.iter_mut().take(limit) {
        if let Some(cache) = backends.get(&result.backend_name).and_then(|backend| {
            backend
                .info_caches()
                .iter()
                .find(|x| x.source_id == result.info.source_id)
        }) {
            result.icon_opt = Some(cache.icon(&result.info));
        }
    }
}

fn sort_results(results: &mut [SearchResult]) {
    results.par_sort_unstable_by(|a, b| {
        a.weight
            .cmp(&b.weight)
            .then_with(|| LANGUAGE_SORTER.compare(&a.info.name, &b.info.name))
            .then_with(|| a.backend_name.cmp(&b.backend_name))
    });
}

/// The apps `filter` gives a weight to, lightest first.
pub fn matching<F>(
    apps: &Apps,
    backends: &Backends,
    icon_limit: usize,
    filter: F,
) -> Vec<SearchResult>
where
    F: Fn(&AppId, &AppInfo, bool) -> Option<i64> + Send + Sync,
{
    let mut results: Vec<SearchResult> = apps
        .par_iter()
        .filter_map(|(id, entries)| {
            let weight = entries
                .iter()
                .filter_map(|entry| filter(id, &entry.info, entry.installed))
                .min()?;
            // The first entry is the preferred one, whichever weighed least.
            let first = entries.first()?;
            Some(SearchResult {
                backend_name: first.backend_name,
                id: id.clone(),
                icon_opt: None,
                info: first.info.clone(),
                weight,
            })
        })
        .collect();
    sort_results(&mut results);
    load_icons(&mut results, backends, icon_limit);
    results
}

/// Apps in any of `categories`, most downloaded first.
pub fn in_categories(
    apps: &Apps,
    backends: &Backends,
    index: &CategoryIndex,
    categories: &[Category],
) -> Vec<SearchResult> {
    // Applets and theme bundles say what they are by what they provide.
    let provides = categories.iter().find_map(|category| match category {
        Category::CosmicApplet => Some("com.system76.CosmicApplet"),
        Category::CosmicThemeBundle => Some("com.system76.CosmicThemeBundle"),
        _ => None,
    });
    if let Some(id) = provides {
        let provide = AppProvide::Id(id.to_string());
        return matching(apps, backends, MAX_RESULTS, |_, info, _| {
            (matches!(info.kind, AppKind::DesktopApplication) && info.provides.contains(&provide))
                .then(|| -(info.monthly_downloads as i64))
        });
    }

    let ids: HashSet<&AppId> = categories
        .iter()
        .filter_map(|category| index.get(category.id()))
        .flatten()
        .collect();
    let mut results: Vec<SearchResult> = ids
        .into_iter()
        .filter_map(|id| {
            let first = apps.get(id)?.first()?;
            Some(SearchResult {
                backend_name: first.backend_name,
                id: id.clone(),
                icon_opt: None,
                info: first.info.clone(),
                weight: -(first.info.monthly_downloads as i64),
            })
        })
        .collect();
    sort_results(&mut results);
    load_icons(&mut results, backends, MAX_RESULTS);
    results
}

/// The newest release that is not dated in the future, as a sort weight.
fn newest_release(info: &AppInfo, now: i64) -> i64 {
    info.releases
        .iter()
        .filter_map(|release| release.timestamp)
        .filter(|timestamp| *timestamp < now)
        .map(|timestamp| -timestamp)
        .fold(0, i64::min)
}

pub fn explore(
    page: ExplorePage,
    apps: &Apps,
    backends: &Backends,
    index: &CategoryIndex,
) -> Vec<SearchResult> {
    let desktop = |info: &AppInfo| matches!(info.kind, AppKind::DesktopApplication);
    let downloads = |info: &AppInfo| -(info.monthly_downloads as i64);
    match page {
        ExplorePage::EditorsChoice => matching(apps, backends, MAX_RESULTS, |id, _, _| {
            EDITORS_CHOICE
                .iter()
                .position(|choice| choice == &id.normalized())
                .map(|x| x as i64)
        }),
        ExplorePage::PopularApps => matching(apps, backends, MAX_RESULTS, |_, info, _| {
            (desktop(info) && info.monthly_downloads > 0).then(|| downloads(info))
        }),
        ExplorePage::MadeForCosmic => {
            let provide = AppProvide::Id("com.system76.CosmicApplication".to_string());
            matching(apps, backends, MAX_RESULTS, |_, info, _| {
                (desktop(info) && info.provides.contains(&provide)).then(|| downloads(info))
            })
        }
        ExplorePage::NewApps => Vec::new(),
        ExplorePage::RecentlyUpdated => {
            let now = chrono::Utc::now().timestamp();
            matching(apps, backends, MAX_RESULTS, |_, info, _| {
                (desktop(info) && !info.releases.is_empty()).then(|| newest_release(info, now))
            })
        }
        _ => in_categories(apps, backends, index, page.categories()),
    }
}

/// How well an app matches a typed phrase; lower is better.
pub fn text_weight(regex: &regex::Regex, info: &AppInfo) -> Option<i64> {
    let stats = |weight: i64| (weight << 56) - (info.monthly_downloads as i64);
    let weigh = |text: &str, weight: i64| {
        let found = regex.find(text)?;
        Some(stats(match (found.start(), found.end() == text.len()) {
            (0, true) => weight,
            (0, false) => weight + 1,
            _ => weight + 2,
        }))
    };
    weigh(&info.name, 0)
        .or_else(|| weigh(&info.summary, 3))
        .or_else(|| weigh(&info.description, 6))
}

fn from_packages(
    backends: &Backends,
    what: &str,
    packages_of: impl Fn(&dyn Backend) -> Result<Vec<Package>, Box<dyn std::error::Error>>,
) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for (backend_name, backend) in backends.iter() {
        match packages_of(backend.as_ref()) {
            Ok(packages) => results.extend(packages.into_iter().map(|package| SearchResult {
                backend_name: *backend_name,
                id: package.id,
                icon_opt: Some(package.icon),
                info: package.info,
                weight: 0,
            })),
            Err(err) => log::warn!("failed to load {what} using backend {backend_name}: {err}"),
        }
    }
    results
}

/// What the search box finds, and whether a single result should be opened:
/// it should when `input` names one thing rather than being a phrase.
pub fn search(input: &str, apps: &Apps, backends: &Backends) -> (Vec<SearchResult>, bool) {
    if let Ok(url) = reqwest::Url::parse(input) {
        match url.scheme() {
            // https://freedesktop.org/software/appstream/docs/sect-AppStream-Misc-URIHandler.html
            "appstream" => {
                let wanted = AppId::new(url.path().trim_start_matches('/'));
                let results = matching(apps, backends, MAX_RESULTS, |id, _, _| {
                    (id == &wanted).then_some(0)
                });
                return (results, true);
            }
            "file" => return (file(url.path(), backends), true),
            // Not a real scheme, but the way to ask for handlers of a type.
            "mime" => {
                let provide = AppProvide::MediaType(url.path().trim_matches('/').to_string());
                let results = matching(apps, backends, MAX_RESULTS, |_, info, _| {
                    info.provides
                        .contains(&provide)
                        .then(|| -(info.monthly_downloads as i64))
                });
                return (results, false);
            }
            scheme => log::warn!("unsupported URL scheme {scheme} in {url}"),
        }
    }
    if input.starts_with('/') && Path::new(input).is_file() {
        return (file(input, backends), true);
    }
    if let Some(codec) = GStreamerCodec::parse(input) {
        return (self::codec(&codec, backends), true);
    }
    let Ok(regex) = regex::RegexBuilder::new(&regex::escape(input))
        .case_insensitive(true)
        .build()
    else {
        return (Vec::new(), false);
    };
    let results = matching(apps, backends, MAX_RESULTS, |_, info, _| {
        if !matches!(info.kind, AppKind::DesktopApplication) {
            return None;
        }
        text_weight(&regex, info)
    });
    (results, false)
}

fn file(path: &str, backends: &Backends) -> Vec<SearchResult> {
    from_packages(backends, path, |backend| backend.file_packages(path))
}

pub fn codec(codec: &GStreamerCodec, backends: &Backends) -> Vec<SearchResult> {
    from_packages(backends, &codec.description, |backend| {
        backend.gstreamer_packages(codec)
    })
}

/// The installed package that `info` describes, if it is installed.
pub fn installed_package<'a>(
    installed: Option<&'a Packages>,
    backend_name: BackendName,
    id: &AppId,
    info: &AppInfo,
) -> Option<&'a Package> {
    installed?
        .iter()
        .filter(|(name, package)| *name == backend_name && package.info.source_id == info.source_id)
        .map(|(_, package)| package)
        .find(|package| {
            // System packages are matched by the package names they hold.
            &package.id == id
                || (package.id.is_system()
                    && !info.pkgnames.is_empty()
                    && info
                        .pkgnames
                        .iter()
                        .all(|name| package.info.pkgnames.contains(name)))
        })
}

/// Every app every backend offers, best source first, and the category index.
pub fn build(backends: &Backends, installed: Option<&Packages>) -> (Apps, CategoryIndex) {
    let entries: Vec<(AppId, AppEntry)> = backends
        .par_iter()
        .flat_map(|(backend_name, backend)| {
            backend
                .info_caches()
                .iter()
                .flat_map(|cache| {
                    cache.infos.iter().map(|(id, info)| {
                        let entry = AppEntry {
                            backend_name: *backend_name,
                            info: info.clone(),
                            installed: installed_package(installed, *backend_name, id, info)
                                .is_some(),
                        };
                        (id.clone(), entry)
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let mut apps = Apps::new();
    for (id, entry) in entries {
        apps.entry(id).or_default().push(entry);
    }
    // System packages are in no catalogue.
    for (backend_name, package) in installed.into_iter().flatten() {
        if package.id.is_system() {
            apps.entry(package.id.clone()).or_default().push(AppEntry {
                backend_name: *backend_name,
                info: package.info.clone(),
                installed: true,
            });
        }
    }
    apps.par_iter_mut().for_each(|(id, entries)| {
        entries.sort_unstable_by(|a, b| {
            b.installed
                .cmp(&a.installed)
                .then_with(|| {
                    priority(b.backend_name, &b.info.source_id, id).cmp(&priority(
                        a.backend_name,
                        &a.info.source_id,
                        id,
                    ))
                })
                .then_with(|| LANGUAGE_SORTER.compare(&a.info.source_id, &b.info.source_id))
                .then_with(|| a.backend_name.cmp(&b.backend_name))
        });
    });

    let mut index = CategoryIndex::new();
    for (id, entries) in apps.iter() {
        if let Some(entry) = entries.first()
            && matches!(entry.info.kind, AppKind::DesktopApplication)
        {
            for category in &entry.info.categories {
                index.entry(category.clone()).or_default().push(id.clone());
            }
        }
    }
    (apps, index)
}

/// Replaces one backend's packages, system packages first and then by name.
pub fn merge(all: &mut Packages, backend_name: BackendName, packages: Packages) {
    all.retain(|(name, _)| *name != backend_name);
    all.extend(packages);
    all.sort_by(|a, b| match (a.1.id.is_system(), b.1.id.is_system()) {
        (true, false) => cmp::Ordering::Less,
        (false, true) => cmp::Ordering::Greater,
        _ => LANGUAGE_SORTER.compare(&a.1.info.name, &b.1.info.name),
    });
}

/// The extra packages that add to `id`, most downloaded first.
pub fn addons(
    backends: &Backends,
    backend_name: BackendName,
    id: &AppId,
    info: &AppInfo,
) -> Vec<(AppId, Arc<AppInfo>)> {
    let mut addons = Vec::new();
    if let Some(backend) = backends.get(&backend_name) {
        for cache in backend.info_caches() {
            if cache.source_id == info.source_id
                && let Some(ids) = cache.addons.get(id)
            {
                addons.extend(
                    ids.iter()
                        .filter_map(|id| Some((id.clone(), cache.infos.get(id)?.clone()))),
                );
            }
        }
    }
    addons.sort_by(|a, b| {
        b.1.monthly_downloads
            .cmp(&a.1.monthly_downloads)
            .then_with(|| LANGUAGE_SORTER.compare(&a.1.name, &b.1.name))
    });
    addons
}

pub fn format_downloads(x: u64) -> String {
    for &(threshold, suffix) in &[
        (1_000_000_000, " B"),
        (100_000_000, "00 M"),
        (10_000_000, "0 M"),
        (1_000_000, " M"),
        (100_000, "00 K"),
        (10_000, "0 K"),
        (1_000, " K"),
    ] {
        if x > threshold {
            return format!("{}{}", x / threshold, suffix);
        }
    }
    x.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, summary: &str, downloads: u64) -> Arc<AppInfo> {
        Arc::new(AppInfo {
            name: name.into(),
            summary: summary.into(),
            monthly_downloads: downloads,
            ..Default::default()
        })
    }

    #[test]
    fn a_name_beats_a_summary_and_downloads_break_ties() {
        let regex = regex::Regex::new("(?i)edit").unwrap();
        let weight = |name, summary, downloads| {
            text_weight(&regex, &info(name, summary, downloads)).unwrap()
        };
        assert!(weight("Edit", "", 0) < weight("Editor", "", 0));
        assert!(weight("Editor", "", 0) < weight("Text Editor", "", 0));
        assert!(weight("Text Editor", "", 0) < weight("Pad", "edit text", 0));
        assert!(weight("Editor", "", 10) < weight("Editor", "", 1));
        assert!(text_weight(&regex, &info("Pad", "notes", 0)).is_none());
    }

    #[test]
    fn downloads_are_shortened() {
        assert_eq!(format_downloads(999), "999");
        assert_eq!(format_downloads(1_500), "1 K");
        assert_eq!(format_downloads(25_000), "20 K");
        assert_eq!(format_downloads(3_000_000), "3 M");
    }
}
