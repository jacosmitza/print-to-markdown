// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Embed Windows PE version metadata for EDR hygiene and signing readiness.

fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set("CompanyName", "Jaco Smit")
            .set("ProductName", "Print to Markdown")
            .set(
                "FileDescription",
                "Local-first Print to Markdown converter, spool watcher, and floating dock",
            )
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
