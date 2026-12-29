// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Embed Windows PE version metadata for EDR hygiene and signing readiness.

fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("CompanyName", "Jaco Smit")
            .set("ProductName", "Print to Markdown")
            .set("FileDescription", "Print to Markdown")
            .set("LegalCopyright", "Copyright (c) 2026 Jaco Smit")
            .set("OriginalFilename", "print-to-markdown.exe")
            .set("InternalName", "print-to-markdown")
            .set("ProductVersion", env!("CARGO_PKG_VERSION"))
            .set("FileVersion", env!("CARGO_PKG_VERSION"));
        if let Err(err) = res.compile() {
            println!("cargo:warning=Could not embed Windows PE version info: {err}");
        }
    }
}
