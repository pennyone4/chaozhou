use std::process::Command;

/// 把提交号编进程序，实测反馈时能对上是哪一版。
fn main() {
    let rev = Command::new("git")
        .args(["describe", "--always", "--dirty", "--abbrev=7"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=CZ_REV={rev}");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/index");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=../addon/build/chaozhou.addon64");
    println!("cargo:rerun-if-changed=../addon/vendor/ReShade64.dll");
    println!("cargo:rerun-if-changed=../addon/vendor/LICENSE-ReShade.txt");
    let mut attrs = tauri_build::Attributes::new();
    // 鸣潮以管理员身份运行，系统不会把按键转交给低一级的程序，所以要提权（只为收到快捷键，ADR-008）。
    // 清单文件里只能写英文字符：中文会被资源编译器改坏，程序直接打不开。
    // 只给正式版带：框架会把清单链接进单元测试程序，调试版也带上则 cargo test 报错 740
    if std::env::var("PROFILE").is_ok_and(|p| p == "release") {
        attrs = attrs.windows_attributes(
            tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest")),
        );
    }
    tauri_build::try_build(attrs).expect("tauri-build 失败");
}
