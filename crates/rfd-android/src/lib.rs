//! Android stand-in for `rfd` 0.15 (which has no Android backend). It has the
//! calls the editor makes; every picker reports "nothing chosen". The editor
//! picks the real crate on every other target (root Cargo.toml).

use std::future::Future;
use std::path::{Path, PathBuf};

/// A picked file or folder.
pub struct FileHandle(PathBuf);

impl FileHandle {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Default)]
pub struct AsyncFileDialog;

impl AsyncFileDialog {
    pub fn new() -> Self {
        Self
    }
    pub fn add_filter(self, _name: impl Into<String>, _extensions: &[impl ToString]) -> Self {
        self
    }
    pub fn set_directory(self, _path: impl AsRef<Path>) -> Self {
        self
    }
    pub fn set_file_name(self, _name: impl Into<String>) -> Self {
        self
    }
    pub fn set_title(self, _title: impl Into<String>) -> Self {
        self
    }
    pub fn pick_file(self) -> impl Future<Output = Option<FileHandle>> + Send {
        log::warn!("file picker is not available on Android yet");
        std::future::ready(None)
    }
    pub fn pick_files(self) -> impl Future<Output = Option<Vec<FileHandle>>> + Send {
        log::warn!("file picker is not available on Android yet");
        std::future::ready(None)
    }
    pub fn pick_folder(self) -> impl Future<Output = Option<FileHandle>> + Send {
        log::warn!("file picker is not available on Android yet");
        std::future::ready(None)
    }
    pub fn save_file(self) -> impl Future<Output = Option<FileHandle>> + Send {
        log::warn!("file picker is not available on Android yet");
        std::future::ready(None)
    }
}
