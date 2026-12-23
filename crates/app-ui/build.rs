fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/rustman.ico");
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/rustman.ico");
        res.set("ProductName", "Rustman");
        res.set("FileDescription", "Rustman — Native Desktop API Client");
        res.set("OriginalFilename", "rustman.exe");
        res.set("InternalName", "rustman");
        res.set("CompanyName", "Rustman Contributors");
        res.set("LegalCopyright", "MIT OR Apache-2.0");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winres failed to embed Windows resources: {err}");
        }
    }
}
