use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<(String, PathBuf)>) {
    let mut entries = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", directory.display()))
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files);
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .expect("walked file is under the stdlib root")
                .to_string_lossy()
                .replace('\\', "/");
            files.push((relative, path));
        }
    }
}

fn main() {
    let root = PathBuf::from("fugue");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect_files(&root, &root, &mut files);
    files.sort_by(|left, right| left.0.cmp(&right.0));
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let mut code = String::new();
    code.push_str("pub const FILES: &[EmbeddedFile] = &[\n");
    for (relative, _) in &files {
        code.push_str(&format!(
            "    EmbeddedFile {{ path: {relative:?}, contents: include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/fugue/{relative}\")) }},\n"
        ));
    }
    code.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::write(out_dir.join("embedded.rs"), code).expect("write generated stdlib sources");
}
