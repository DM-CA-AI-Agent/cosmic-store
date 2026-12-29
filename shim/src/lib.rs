//! The Store's backends and appstream cache describe icons with
//! `cosmic::widget::icon`. They are shared with the libcosmic app unchanged, so
//! this crate stands in for `cosmic` and keeps only what they use: an icon is a
//! file, or a name still to be looked up in the icon theme.

pub mod widget {
    pub mod icon {
        use std::path::PathBuf;

        #[derive(Clone, Debug, Eq, Hash, PartialEq)]
        pub enum Handle {
            Path(PathBuf),
            Name(String),
        }

        /// What the libcosmic app's navigation returns. Nothing draws it here.
        pub struct Icon;

        pub struct Named {
            name: String,
            size: u16,
        }

        impl Named {
            pub fn size(mut self, size: u16) -> Self {
                self.size = size;
                self
            }

            pub fn path(self) -> Option<PathBuf> {
                cosmic_freedesktop_icons::lookup(&self.name)
                    .with_theme("Cosmic")
                    .with_size(self.size)
                    .with_cache()
                    .find()
            }

            pub fn handle(self) -> Handle {
                Handle::Name(self.name)
            }
        }

        pub fn from_name(name: impl Into<String>) -> Named {
            Named {
                name: name.into(),
                size: 64,
            }
        }

        pub fn from_path(path: PathBuf) -> Handle {
            Handle::Path(path)
        }
    }
}
