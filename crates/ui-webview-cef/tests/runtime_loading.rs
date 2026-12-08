// SPDX-License-Identifier: Apache-2.0 OR MIT
#![cfg(target_os = "linux")]

use cef_dll_sys::runtime_loading::{LoadError, load_library};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn fixture(
    directory: &Path,
    name: &str,
    major: i32,
    hash: &str,
    missing: bool,
) -> Result<PathBuf, Box<dyn Error>> {
    let bindings =
        include_str!("../../../vendor/cef-dll-sys/src/bindings/x86_64_unknown_linux_gnu.rs");
    let mut source = format!(
        "int cef_version_info(int entry) {{ int version[] = {{{major}, 0, 7}}; return version[entry]; }}\n\
         const char *cef_api_hash(int version, int entry) {{ return \"{hash}\"; }}\n\
         int cef_api_version(void) {{ return 999999; }}\n"
    );
    for declaration in bindings.split("pub fn ").skip(1) {
        let function = declaration
            .split('(')
            .next()
            .ok_or("missing function name")?;
        if function == "cef_api_hash"
            || function == "cef_api_version"
            || (missing && function == "cef_initialize")
        {
            continue;
        }
        // Only the three explicitly typed entry points above are ever called in this fixture.
        source.push_str(&format!("void {function}(void) {{}}\n"));
    }
    let input = directory.join(format!("{name}.c"));
    let output = directory.join(format!("{name}.so"));
    fs::write(&input, source)?;
    let status = Command::new("cc")
        .args(["-shared", "-fPIC"])
        .arg(input)
        .arg("-o")
        .arg(&output)
        .status()?;
    if !status.success() {
        return Err(format!("fixture compiler: {status}").into());
    }
    Ok(output)
}

#[test]
fn failed_candidates_do_not_publish_and_success_pins_one_complete_table()
-> Result<(), Box<dyn Error>> {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cef-loader");
    fs::create_dir_all(&directory)?;
    let hash = "07f10587c4b38746a5ca0447b8aafd437d9d893c";
    let wrong_version = fixture(&directory, "wrong-version", 157, hash, false)?;
    let missing_symbol = fixture(&directory, "missing-symbol", 158, hash, true)?;
    let wrong_hash = fixture(&directory, "wrong-hash", 158, "wrong hash", false)?;
    let valid = fixture(&directory, "valid", 158, hash, false)?;
    let other = fixture(&directory, "other", 158, hash, false)?;
    // SAFETY: all fixture code is built above; only its correctly typed entry points are called.
    unsafe {
        assert!(matches!(
            load_library(Path::new("relative.so")),
            Err(LoadError::InvalidPath)
        ));
        assert!(matches!(
            load_library(&directory.join("absent.so")),
            Err(LoadError::Io(_))
        ));
        assert!(matches!(
            load_library(&wrong_version),
            Err(LoadError::Incompatible { .. })
        ));
        let error = load_library(&missing_symbol).expect_err("a complete table is required");
        assert!(
            matches!(error, LoadError::Library(_)) && error.to_string().contains("cef_initialize")
        );
        assert!(matches!(
            load_library(&wrong_hash),
            Err(LoadError::Incompatible { .. })
        ));
    }
    std::thread::scope(|scope| {
        let loads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    // SAFETY: this is the trusted fixture built above; loading is serialized internally.
                    unsafe { load_library(&valid) }
                        .expect("failed attempts must not poison a later load")
                })
            })
            .collect();
        for load in loads {
            assert_eq!(load.join().expect("loader thread"), valid);
        }
    });
    // SAFETY: the complete table was loaded above; this fixture implements this exact signature.
    unsafe {
        assert!(matches!(
            load_library(&other),
            Err(LoadError::AlreadyLoaded(_))
        ));
        fs::remove_file(&valid)?;
        assert_eq!(cef_dll_sys::cef_api_version(), 999999);
    }
    Ok(())
}
