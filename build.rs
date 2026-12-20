//! 构建脚本：把图标、版本信息与 DPI 清单嵌入 exe 资源。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");

    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        // 直接嵌入清单文件：以字符串方式嵌入会在每行前加空格，
        // 使 XML 声明不在文档开头，导致 Windows 报“并行配置不正确”。
        resource.set_manifest_file("assets/app.manifest");
        resource.set("FileDescription", "ClassTools");
        resource.set("ProductName", "ClassTools");
        resource.set("LegalCopyright", "MIT License · Bu Xin");
        resource.set("OriginalFilename", "ClassTools.exe");
        resource.set("FileVersion", env!("CARGO_PKG_VERSION"));
        resource.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        resource
            .compile()
            .expect("嵌入 Windows 资源失败（需要 Windows SDK 的 rc.exe）");
    }
}
