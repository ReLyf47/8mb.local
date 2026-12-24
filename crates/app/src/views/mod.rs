pub mod batch;
pub mod compress;
pub mod history;
pub mod queue;
pub mod settings;

use std::path::Path;

pub fn open_file_or_folder(path: &Path) {
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = open::that_detached(&p);
    });
}

pub fn show_in_folder(path: &Path) {
    if let Some(parent) = path.parent() {
        open_file_or_folder(parent);
    }
}
