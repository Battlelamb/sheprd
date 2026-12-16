//! Stage the experimental layout outside the tree embedded in normal builds.
use std::{fs, io, path::Path};

pub fn stage(manifest: &Path, out: &Path) -> io::Result<()> {
    let app = out.join("moondata-app");
    if app.exists() {
        fs::remove_dir_all(&app)?;
    }
    for source in ["moonframe/app", "moonframe/moondata"] {
        println!("cargo:rerun-if-changed={source}");
        copy_tree(&manifest.join(source), &app)?;
    }
    Ok(())
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let to = target.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            copy_tree(&item.path(), &to)?;
        } else if kind.is_file() {
            fs::copy(item.path(), to)?;
        }
    }
    Ok(())
}
