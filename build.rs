fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Better Runcher");
        res.set(
            "FileDescription",
            "Mod launcher for Total War: SHOGUN 2 (Steam Workshop)",
        );
        res.set("CompanyName", "ghostySRC");
        res.set("OriginalFilename", "better-runcher.exe");
        res.set("LegalCopyright", "MIT License");
        res.compile()
            .expect("Failed to compile Windows icon resource");
    }
}
