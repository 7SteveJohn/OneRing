use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(status) = Command::new("rc.exe").arg("/?").output() {
        let _ = status;
        return Some(PathBuf::from("rc.exe"));
    }

    let kits_roots = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];

    for root in kits_roots {
        let root_path = Path::new(root);
        if !root_path.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root_path) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for ver in versions {
            let candidate = ver.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
            let x86 = ver.join("x86").join("rc.exe");
            if x86.is_file() {
                return Some(x86);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_path = manifest_dir.join("assets").join("app.rc");
    let ico_path = manifest_dir.join("assets").join("app.ico");
    if !rc_path.is_file() || !ico_path.is_file() {
        println!("cargo:warning=缺少 assets/app.rc 或 assets/app.ico，跳过图标资源嵌入。");
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=未找到 rc.exe，跳过图标与清单资源嵌入（回退使用系统默认图标）。");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("app.res");
    let assets_dir = manifest_dir.join("assets");

    let output = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/c65001")
        .arg("/I")
        .arg(&assets_dir)
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .output();

    match output {
        Ok(out) if out.status.success() && res_path.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            println!(
                "cargo:warning=rc.exe 编译资源失败，已优雅回退。stdout={stdout} stderr={stderr}"
            );
        }
        Err(e) => {
            println!("cargo:warning=调用 rc.exe 失败 ({e})，已优雅回退。");
        }
    }
}
