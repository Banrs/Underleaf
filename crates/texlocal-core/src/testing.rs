//! What the unit tests set up alike.

use std::path::Path;

use crate::paths::Project;
use crate::{BUILD_DIR, HISTORY_DIR, SETTINGS_FILE};

#[path = "../tests/common/files.rs"]
mod files;

pub(crate) use files::*;

/// A project of `files` in the folder `root`, which needn't exist yet.
pub(crate) fn project(root: &Path, files: &[(&str, &str)]) -> Project {
    write(root, files);
    Project {
        root: root.to_owned(),
        settings: root.join(SETTINGS_FILE),
        ui: root.join("ui.json"),
        build: root.join(BUILD_DIR),
        history: root.join(HISTORY_DIR),
    }
}
