//! The symbolic icons the Store ships, built into the program.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$((
            concat!("icons/", $name, ".svg"),
            include_bytes!(concat!("../../res/icons/", $name, ".svg")),
        )),*];
    };
}

icons!(
    "store-applets-symbolic",
    "store-constellations-symbolic",
    "store-create-symbolic",
    "store-develop-symbolic",
    "store-game-symbolic",
    "store-home-symbolic",
    "store-installed-symbolic",
    "store-learn-symbolic",
    "store-relax-symbolic",
    "store-socialize-symbolic",
    "store-updates-symbolic",
    "store-utilities-symbolic",
    "store-work-symbolic",
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, data)| Cow::Borrowed(*data)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}
