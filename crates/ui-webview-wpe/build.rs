use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=src/wpe_shim.c");
    println!("cargo:rerun-if-env-changed=WPE_WEBKIT_ROOT");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_SYSROOT_DIR");
    if std::env::var_os("CARGO_FEATURE_RUNTIME").is_none() {
        return Ok(());
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return Ok(());
    }

    let output = std::env::var_os("OUT_DIR")
        .ok_or_else(|| io::Error::other("OUT_DIR is not set by Cargo"))?;
    let object = Path::new(&output).join("wpe_shim.o");
    let root = std::env::var_os("WPE_WEBKIT_ROOT").map(PathBuf::from);
    let mut command = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
    command.args([
        "-std=c11", "-O2", "-fPIC", "-Wall", "-Wextra", "-Werror", "-c",
    ]);
    command.arg("-I");
    command.arg("src");
    add_cflags(&mut command, "glib-2.0", "libsoup-3.0")?;

    match root {
        Some(root) => {
            let include = root.join("usr/include/wpe-webkit-2.0");
            command.arg("-I").arg(&include);
            command.arg("-I").arg(include.join("wpe-platform"));
            println!(
                "cargo:rustc-link-search=native={}",
                root.join("usr/lib").display()
            );
            println!("cargo:rustc-link-lib=WPEWebKit-2.0");
            println!(
                "cargo:rustc-link-arg=-Wl,-rpath,{}",
                root.join("usr/lib").display()
            );
            println!(
                "cargo:rustc-env=UI_WEBVIEW_WPE_BUILD_HELPERS={}",
                root.join("usr/lib/wpe-webkit-2.0").display()
            );
            add_link_flags("glib-2.0", "libsoup-3.0")?;
        }
        None => {
            add_cflags(&mut command, "wpe-webkit-2.0", "wpe-platform-headless-2.0")?;
            add_link_flags("wpe-webkit-2.0", "wpe-platform-headless-2.0")?;
            let libdir = pkg_config(&["--variable=libdir", "wpe-webkit-2.0"])?;
            println!(
                "cargo:rustc-env=UI_WEBVIEW_WPE_BUILD_HELPERS={}",
                Path::new(libdir.trim()).join("wpe-webkit-2.0").display()
            );
        }
    }

    let status = command
        .arg("src/wpe_shim.c")
        .arg("-o")
        .arg(&object)
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not run the C compiler: {error}"),
            )
        })?;
    if !status.success() {
        return Err(io::Error::other(format!("C compiler exited with {status}")).into());
    }

    let archive = Path::new(&output).join("libui_webview_wpe_shim.a");
    let status = Command::new(std::env::var_os("AR").unwrap_or_else(|| "ar".into()))
        .arg("crs")
        .arg(&archive)
        .arg(&object)
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not run ar for the WPE C shim: {error}"),
            )
        })?;
    if !status.success() {
        return Err(io::Error::other(format!("ar failed with {status} for the WPE C shim")).into());
    }
    println!(
        "cargo:rustc-link-search=native={}",
        Path::new(&output).display()
    );
    println!("cargo:rustc-link-lib=static=ui_webview_wpe_shim");
    Ok(())
}

fn add_cflags(command: &mut Command, packages: &str, also: &str) -> Result<(), Box<dyn Error>> {
    let mut all = String::from(packages);
    all.push(' ');
    all.push_str(also);
    let output = pkg_config(&["--cflags", &all])?;
    command.args(output.split_whitespace());
    Ok(())
}

fn add_link_flags(packages: &str, also: &str) -> Result<(), Box<dyn Error>> {
    let mut all = String::from(packages);
    all.push(' ');
    all.push_str(also);
    let output = pkg_config(&["--libs", &all])?;
    for argument in output.split_whitespace() {
        if let Some(path) = argument.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={path}");
        } else if let Some(library) = argument.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={library}");
        } else {
            println!("cargo:rustc-link-arg={argument}");
        }
    }
    Ok(())
}

fn pkg_config(arguments: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = Command::new("pkg-config")
        .args(arguments)
        .output()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("could not run pkg-config: {error}"))
        })?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "pkg-config failed for WPE WebKit; install the system `wpewebkit` package or set WPE_WEBKIT_ROOT: {}",
            String::from_utf8_lossy(&output.stderr)
        ))
        .into());
    }
    let output = String::from_utf8(output.stdout).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("pkg-config output is not UTF-8: {error}"),
        )
    })?;
    Ok(output.trim().to_owned())
}
