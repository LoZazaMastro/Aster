//! Classify only the application Windows would activate for this user's AUMID.
//! A family may contain both a UWP game and a full-trust desktop companion.

pub(super) fn is_uwp(aumid: &str) -> bool {
    let Some((family, id)) = aumid.split_once('!') else { return false; };
    if family.is_empty() || id.is_empty() || id.contains('!') || aumid.contains('\0') { return false; }
    let Some(path) = registered_manifest(family) else { return false; };
    std::fs::read_to_string(path).is_ok_and(|xml| uwp_application(&xml, id))
}

fn registered_manifest(family: &str) -> Option<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Storage::Packaging::Appx::{FindPackagesByPackageFamily, GetPackagePathByFullName,
            PACKAGE_FILTER_HEAD, PACKAGE_FULL_NAME_MAX_LENGTH},
    };

    // HEAD skips bundles, resource packs and optional packages. Fail closed if
    // Windows returns no main package or multiple registrations during an update.
    let family: Vec<u16> = family.encode_utf16().chain([0]).collect();
    let mut buffer = [0u16; PACKAGE_FULL_NAME_MAX_LENGTH as usize + 1];
    let mut size = buffer.len() as u32;
    let mut count = 1u32;
    let mut name = null_mut();
    unsafe {
        if FindPackagesByPackageFamily(family.as_ptr(), PACKAGE_FILTER_HEAD, &mut count, &mut name,
            &mut size, buffer.as_mut_ptr(), null_mut()) != ERROR_SUCCESS || count != 1 || name.is_null() {
            return None;
        }
        let mut length = 0u32;
        if GetPackagePathByFullName(name, &mut length, null_mut()) != ERROR_INSUFFICIENT_BUFFER
            || !(2..=32768).contains(&length) { return None; }
        let mut path = vec![0u16; length as usize];
        if GetPackagePathByFullName(name, &mut length, path.as_mut_ptr()) != ERROR_SUCCESS { return None; }
        let end = path.iter().position(|&c| c == 0)?;
        let dir = PathBuf::from(OsString::from_wide(&path[..end]));
        dir.is_absolute().then(|| dir.join("AppxManifest.xml"))
    }
}

fn uwp_application(xml: &str, id: &str) -> bool {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return false; };
    let package = doc.root_element();
    if package.tag_name().name() != "Package" { return false; }
    let namespace = package.tag_name().namespace();
    let mut apps = package.children().filter(|n| n.has_tag_name("Applications") && n.tag_name().namespace() == namespace)
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name("Application") && n.tag_name().namespace() == namespace &&
            n.attribute("Id").is_some_and(|app| app.eq_ignore_ascii_case(id)));
    let Some(app) = apps.next() else { return false; };
    if apps.next().is_some() { return false; }

    // Attribute prefixes vary. Reject contradictory or unknown declarations.
    // appContainer alone is insufficient: packaged desktop apps can use it too.
    let mut windows_app = false;
    for attr in app.attributes() {
        match attr.name() {
            "RuntimeBehavior" if attr.value().eq_ignore_ascii_case("windowsApp") => windows_app = true,
            "TrustLevel" if attr.value().eq_ignore_ascii_case("appContainer") => {}
            "RuntimeBehavior" | "TrustLevel" => return false,
            _ => {}
        }
    }
    let Some(entry) = app.attribute("EntryPoint") else { return windows_app; };
    if entry.eq_ignore_ascii_case("Windows.FullTrustApplication")
        || entry.eq_ignore_ascii_case("Windows.PartialTrustApplication") { return false; }
    // Older UWP manifests identify the app by its WinRT activatable class.
    windows_app || (entry.contains('.') && entry.split('.').all(|segment|
        !segment.is_empty() && segment.chars().all(|c| c.is_alphanumeric() || c == '_')))
}

#[cfg(test)]
mod tests {
    use super::uwp_application;

    #[test]
    fn package_kind_matches_only_the_requested_application() {
        let xml = r#"<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
            <Applications>
                <Application Id="Tools" EntryPoint="Windows.FullTrustApplication"/>
                <Application Id="OpusReleaseFinal" EntryPoint="Forza.App"/>
                <Application Id="App" EntryPoint="cuphead.App"/>
            </Applications></Package>"#;
        assert!(uwp_application(xml, "opusreleasefinal"));
        assert!(uwp_application(xml, "App"));
        assert!(!uwp_application(xml, "Tools"));
        assert!(!uwp_application(xml, "missing"));
        assert!(!uwp_application(&xml.replace("Tools", "APP"), "App"));
        assert!(!uwp_application("<Package", "App"));
    }

    #[test]
    fn package_kind_rejects_desktop_and_unknown_even_with_container_or_nested_uwp() {
        let check = |attrs: &str| uwp_application(&format!(r#"<Package xmlns:x="http://schemas.microsoft.com/appx/manifest/uap/windows10/10">
            <Applications><Application Id="Test" {attrs}>
                <Extensions><Extension x:RuntimeBehavior="windowsApp" /></Extensions>
            </Application></Applications></Package>"#), "Test");
        assert!(check(r#"x:RuntimeBehavior="windowsApp" x:TrustLevel="appContainer""#));
        assert!(check(r#"EntryPoint="Studio.Game" x:TrustLevel="appContainer""#));
        for attrs in [
            "", r#"x:TrustLevel="appContainer""#, r#"EntryPoint="unknown""#,
            r#"EntryPoint="windows.FULLTrustApplication""#,
            r#"EntryPoint="windows.partialTrustApplication" x:TrustLevel="appContainer""#,
            r#"EntryPoint="Studio.Game" x:TrustLevel="mediumIL""#,
            r#"EntryPoint="Studio.Game" x:RuntimeBehavior="packagedClassicApp""#,
            r#"EntryPoint="Studio.Game" x:RuntimeBehavior="win32App" x:TrustLevel="appContainer""#,
            r#"EntryPoint="Studio.Game" x:RuntimeBehavior="appSilo""#,
        ] { assert!(!check(attrs), "{attrs}"); }
    }
}
