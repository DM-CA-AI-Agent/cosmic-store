//! Lists of apps to show, and the cache of the explore page. The cache file has
//! the same layout as the libcosmic app's, so either one can read it.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use cosmic::widget::icon;

use crate::app_id::AppId;
use crate::app_info::AppInfo;
use crate::backend::{BackendName, Backends};
use crate::explore::ExplorePage;

pub const MAX_RESULTS: usize = 100;

#[derive(Clone, Debug)]
pub struct SearchResult {
    pub backend_name: BackendName,
    pub id: AppId,
    pub icon_opt: Option<icon::Handle>,
    /// From the preferred source.
    pub info: Arc<AppInfo>,
    pub weight: i64,
}

#[derive(Clone, Debug, bitcode::Decode, bitcode::Encode)]
struct CachedSearchResult {
    backend_name: String,
    id: AppId,
    info: AppInfo,
    icon_path: Option<String>,
    weight: i64,
}

#[derive(Clone, Debug, bitcode::Decode, bitcode::Encode)]
pub struct CachedExploreResults {
    results: Vec<(ExplorePage, Vec<CachedSearchResult>)>,
}

impl CachedExploreResults {
    fn cache_path() -> Option<PathBuf> {
        dirs::cache_dir().map(|p| p.join("cosmic-store").join("explore_cache.bin.zst"))
    }

    pub fn load() -> Option<Self> {
        let compressed = std::fs::read(Self::cache_path()?).ok()?;
        let data = zstd::decode_all(compressed.as_slice()).ok()?;
        bitcode::decode(&data).ok()
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::cache_path().ok_or("no cache dir")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let compressed = zstd::encode_all(bitcode::encode(self).as_slice(), 3)?;
        std::fs::write(&path, &compressed)?;
        Ok(())
    }

    pub fn from_results(
        results: &HashMap<ExplorePage, Vec<SearchResult>>,
        backends: &Backends,
    ) -> Self {
        let results = results
            .iter()
            .map(|(page, search_results)| {
                let cached = search_results
                    .iter()
                    .take(MAX_RESULTS)
                    .map(|r| CachedSearchResult {
                        backend_name: r.backend_name.to_string(),
                        id: r.id.clone(),
                        info: (*r.info).clone(),
                        icon_path: backends
                            .get(&r.backend_name)
                            .and_then(|backend| {
                                backend
                                    .info_caches()
                                    .iter()
                                    .find(|c| c.source_id == r.info.source_id)
                            })
                            .and_then(|cache| cache.icon_path_for_info(&r.info))
                            .map(|p| p.to_string_lossy().into_owned()),
                        weight: r.weight,
                    })
                    .collect();
                (*page, cached)
            })
            .collect();
        Self { results }
    }

    pub fn to_results(&self) -> HashMap<ExplorePage, Vec<SearchResult>> {
        self.results
            .iter()
            .map(|(page, cached)| {
                let results = cached
                    .iter()
                    .filter_map(|c| {
                        Some(SearchResult {
                            backend_name: c.backend_name.parse().ok()?,
                            id: c.id.clone(),
                            icon_opt: Some(match &c.icon_path {
                                Some(path) => icon::from_path(PathBuf::from(path)),
                                None => icon::from_name("package-x-generic").handle(),
                            }),
                            info: Arc::new(c.info.clone()),
                            weight: c.weight,
                        })
                    })
                    .collect();
                (*page, results)
            })
            .collect()
    }
}
