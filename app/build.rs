//! Windows: puts the app icon, name and version in the .exe, for the taskbar,
//! Explorer and the file's Properties.

fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../packaging/icons/skillsmate.ico");
        // The version attributes come from the package version.
        res.set("ProductName", "SkillsMate");
        res.set("FileDescription", "SkillsMate");
        res.set("CompanyName", "HomieLab.com");
        res.set("LegalCopyright", "Copyright (c) 2026 HomieLab.com");
        res.set("OriginalFilename", "skillsmate.exe");
        res.compile().expect("couldn't embed the Windows icon");
    }
}
