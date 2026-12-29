// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Gives the viewer its icon and has Windows treat it as what it is: a
//! program of today that sees pixels as they are and needs no administrator.

use std::{env, error::Error};

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/>
</requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
</application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
<activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
</windowsSettings></application>
</assembly>"#;

fn main() -> Result<(), Box<dyn Error>> {
    const ICON: &str = "../../web/app/public/favicon.ico";
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    if env::var("CARGO_CFG_TARGET_ENV")? == "msvc" {
        // Windows Server has it only once somebody has added it: the viewer
        // starts all the same, and says so.
        println!("cargo::rustc-link-arg-bins=/DELAYLOAD:mfplat.dll");
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
        // Not everything built from here uses it, such as the tests.
        println!("cargo::rustc-link-arg-bins=/IGNORE:4199");
    }
    winresource::WindowsResource::new()
        .set_icon_with_id(ICON, "1")
        .set("ProductName", "Outpost")
        .set("FileDescription", "Outpost Viewer")
        .set("CompanyName", "Quartz Systems")
        .set("LegalCopyright", "Copyright (C), 2026 Quartz Systems")
        .set_manifest(MANIFEST)
        .compile()?;
    Ok(())
}
