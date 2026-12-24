//! Whether the folder Aster is installed in can be changed only by administrators.
//!
//! The setup's task «\Aster\Setup controller» starts aster.exe with administrator rights and no
//! Windows prompt. That is only sound while nobody but an administrator can put another program in
//! aster.exe's place. Program Files is such a folder; a folder on a games drive usually is not: every
//! account may write there, so any program of the player could swap aster.exe and be started as
//! administrator by the task. Aster therefore reads the real permissions, of aster.exe, of the
//! libraries next to it, of the folder and of every folder above it, each time before it creates,
//! keeps or uses the task. When they are not tight the task is never used and Windows asks, as it
//! does for any other program.

use std::path::Path;

/// Who an entry of a permission list is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// Administrators, SYSTEM or TrustedInstaller.
    Trusted,
    /// «CREATOR OWNER» and «OWNER RIGHTS»: whoever owns the object, and the owner is checked apart.
    Owner,
    /// Anybody else: Users, Authenticated Users, Everyone, one account.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Allow,
    Deny,
    /// A kind of entry this code does not read (conditional, per-object): taken as allowing everything.
    Unknown,
}

/// One entry of a permission list.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub holder: Holder,
    pub kind: Kind,
    pub rights: u32,
    /// The entry is only handed down to what is created inside; it gives nothing on the folder itself.
    pub inherit_only: bool,
}

/// The permissions of one file or folder.
#[derive(Clone, Debug)]
pub(crate) struct Guard {
    pub owner_trusted: bool,
    /// None: the object has no permission list, so Windows lets everybody do everything.
    pub entries: Option<Vec<Entry>>,
}

/// Where an object sits relative to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// aster.exe, a library next to it, or the install folder.
    Program,
    /// A folder above the install folder.
    Above,
}

const FILE_WRITE_DATA: u32 = 0x2; // on a folder: add a file
const FILE_APPEND_DATA: u32 = 0x4; // on a folder: add a subfolder
const FILE_WRITE_EA: u32 = 0x10;
const FILE_DELETE_CHILD: u32 = 0x40;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const DELETE: u32 = 0x1_0000;
const WRITE_DAC: u32 = 0x4_0000;
const WRITE_OWNER: u32 = 0x8_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

/// Anything that changes the program or what sits next to it.
const CHANGES_PROGRAM: u32 = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_DELETE_CHILD
    | FILE_WRITE_ATTRIBUTES | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE;
/// On a folder above: renaming or removing what is inside it, the folder itself, or its permissions.
/// Adding a new folder there (every account may, at the root of C:) cannot replace one that exists.
const SWAPS_FOLDER: u32 = FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;

/// Whether only administrators can change this object in a way that matters for its place.
/// Refusals («deny») are not counted in anybody's favour: only what is granted is looked at.
pub(crate) fn sealed(guard: &Guard, place: Place) -> bool {
    let Some(entries) = guard.entries.as_ref() else { return false };
    if !guard.owner_trusted { return false; }
    let forbidden = match place { Place::Program => CHANGES_PROGRAM, Place::Above => SWAPS_FOLDER };
    entries.iter().all(|entry| {
        if entry.holder != Holder::Other || entry.kind == Kind::Deny { return true; }
        // Above the install folder an inherit-only entry concerns other folders, not this path.
        if place == Place::Above && entry.inherit_only { return true; }
        entry.kind == Kind::Allow && entry.rights & forbidden == 0
    })
}

/// Whether the task may exist for a program whose files and folders have these permissions:
/// every one of them sealed, and at least the program and its folder were read.
pub(crate) fn may_hold_task(chain: &[(Place, Guard)]) -> bool {
    chain.iter().filter(|(place, _)| *place == Place::Program).count() >= 2
        && chain.iter().all(|(place, guard)| sealed(guard, *place))
}

/// A SID as its authority and sub-authorities, e.g. (5, [32, 544]) for Administrators.
pub(crate) fn holder_of(authority: u64, parts: &[u32]) -> Holder {
    const TRUSTED_INSTALLER: [u32; 6] = [80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464];
    match (authority, parts) {
        (5, [32, 544]) | (5, [18]) => Holder::Trusted,
        (5, parts) if parts == TRUSTED_INSTALLER => Holder::Trusted,
        (3, [0]) | (3, [4]) => Holder::Owner,
        _ => Holder::Other,
    }
}

/// What to do with the task, from what was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskFate {
    /// The folder is tight: the task may be created, kept and used.
    Keep,
    /// The folder can be changed by ordinary programs and the task is there: remove it.
    Remove,
    /// The folder can be changed by ordinary programs and there is no task: nothing to do.
    Absent,
}

pub(crate) fn task_fate(folder_sealed: bool, task_exists: bool) -> TaskFate {
    match (folder_sealed, task_exists) {
        (true, _) => TaskFate::Keep,
        (false, true) => TaskFate::Remove,
        (false, false) => TaskFate::Absent,
    }
}

/// The permissions of `path`, or None when Windows does not give them.
fn guard_of(path: &Path) -> Option<Guard> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{GetAce, GetFileSecurityW, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
        GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount, IsValidSid, ACCESS_ALLOWED_ACE, ACL,
        DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSID};
    unsafe fn holder(sid: PSID) -> Holder {
        if sid.is_null() || IsValidSid(sid) == 0 { return Holder::Other; }
        let authority = (*GetSidIdentifierAuthority(sid)).Value.iter().fold(0u64, |all, byte| all << 8 | u64::from(*byte));
        let count = u32::from(*GetSidSubAuthorityCount(sid));
        let parts: Vec<u32> = (0..count).map(|index| *GetSidSubAuthority(sid, index)).collect();
        holder_of(authority, &parts)
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    unsafe {
        let mut needed = 0u32;
        GetFileSecurityW(wide.as_ptr(), wanted, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 || needed > 1 << 20 { return None; }
        // u64 storage keeps the descriptor aligned for the structures read out of it.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        let descriptor = buffer.as_mut_ptr().cast();
        if GetFileSecurityW(wide.as_ptr(), wanted, descriptor, needed, &mut needed) == 0 { return None; }
        let (mut owner, mut defaulted): (PSID, i32) = (std::ptr::null_mut(), 0);
        if GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) == 0 { return None; }
        let owner_trusted = holder(owner) == Holder::Trusted;
        let (mut present, mut list): (i32, *mut ACL) = (0, std::ptr::null_mut());
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut list, &mut defaulted) == 0 { return None; }
        if present == 0 || list.is_null() { return Some(Guard { owner_trusted, entries: None }); }
        let mut entries = Vec::new();
        for index in 0..u32::from((*list).AceCount) {
            let mut ace = std::ptr::null_mut();
            if GetAce(list, index, &mut ace) == 0 { return None; }
            let ace = ace as *const ACCESS_ALLOWED_ACE;
            let header = (*ace).Header;
            let inherit_only = u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0;
            // 0 and 1 are the plain «allow» and «deny» entries, which share one layout.
            entries.push(match header.AceType {
                0 | 1 => Entry {
                    holder: holder(std::ptr::addr_of!((*ace).SidStart) as PSID),
                    kind: if header.AceType == 0 { Kind::Allow } else { Kind::Deny },
                    rights: (*ace).Mask, inherit_only,
                },
                _ => Entry { holder: Holder::Other, kind: Kind::Unknown, rights: u32::MAX, inherit_only },
            });
        }
        Some(Guard { owner_trusted, entries: Some(entries) })
    }
}

/// The program, the libraries beside it, its folder and every folder above, with their permissions.
/// None as soon as one of them cannot be read: what cannot be checked is not trusted.
fn chain_of(exe: &Path) -> Option<Vec<(Place, Guard)>> {
    let folder = exe.parent()?;
    let mut chain = vec![(Place::Program, guard_of(exe)?), (Place::Program, guard_of(folder)?)];
    // Windows loads a program's libraries from its own folder first.
    for entry in std::fs::read_dir(folder).ok()?.take(4096) {
        let path = entry.ok()?.path();
        let library = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("exe"));
        if library && path != exe { chain.push((Place::Program, guard_of(&path)?)); }
    }
    for above in folder.ancestors().skip(1) {
        chain.push((Place::Above, guard_of(above)?));
    }
    Some(chain)
}

/// Whether aster.exe at `exe` sits where only administrators can change it.
pub(crate) fn sealed_install(exe: &Path) -> bool {
    // A plain local path only: nothing relative, no network share, no device path.
    if !crate::gog_move::plain_folder(exe) { return false; }
    // A disk of this PC: on a network or removable drive the files are in somebody else's hands.
    let Some(root) = exe.ancestors().last() else { return false };
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(root.as_os_str()).chain([0]).collect();
    const DRIVE_FIXED: u32 = 3;
    if unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED { return false; }
    chain_of(exe).is_some_and(|chain| may_hold_task(&chain))
}

/// Whether this process runs with administrator rights.
pub(crate) fn elevated() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return false; }
        let (mut value, mut size) = (0u32, 0u32);
        let read = GetTokenInformation(token, TokenElevation, (&mut value as *mut u32).cast(), 4, &mut size);
        CloseHandle(token);
        read != 0 && value != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ_EXECUTE: u32 = 0x1200A9;
    const MODIFY: u32 = 0x1301BF;
    const FULL: u32 = 0x1F01FF;

    fn entry(holder: Holder, rights: u32) -> Entry { Entry { holder, kind: Kind::Allow, rights, inherit_only: false } }
    fn handed_down(holder: Holder, rights: u32) -> Entry { Entry { inherit_only: true, ..entry(holder, rights) } }
    fn guard(entries: Vec<Entry>) -> Guard { Guard { owner_trusted: true, entries: Some(entries) } }

    /// What Windows puts on Program Files and on what is created inside it.
    fn program_files() -> Guard {
        guard(vec![entry(Holder::Trusted, FULL), entry(Holder::Trusted, MODIFY), entry(Holder::Other, READ_EXECUTE),
            handed_down(Holder::Owner, GENERIC_ALL), handed_down(Holder::Other, 0xA000_0000)])
    }

    /// The root of C: as Windows makes it: any signed-in account may add a folder there, and what
    /// it hands down gives Modify on new folders, but nobody may rename or remove what exists.
    fn system_root() -> Guard {
        guard(vec![entry(Holder::Trusted, FULL), entry(Holder::Other, READ_EXECUTE),
            entry(Holder::Other, FILE_APPEND_DATA), handed_down(Holder::Other, MODIFY | GENERIC_ALL)])
    }

    /// A games drive: every signed-in account has Modify on everything.
    fn games_drive() -> Guard {
        guard(vec![entry(Holder::Trusted, FULL), entry(Holder::Other, MODIFY), handed_down(Holder::Other, GENERIC_ALL)])
    }

    #[test]
    fn program_files_may_hold_the_task() {
        let chain = [(Place::Program, program_files()), (Place::Program, program_files()), (Place::Program, program_files()),
            (Place::Above, program_files()), (Place::Above, system_root())];
        assert!(may_hold_task(&chain));
    }

    #[test]
    fn a_games_drive_may_not() {
        // F:\Games\Aster: the file, the folder and the drive all let ordinary programs write.
        let open = [(Place::Program, games_drive()), (Place::Program, games_drive()), (Place::Above, games_drive())];
        assert!(!may_hold_task(&open));
        // The folder was locked by hand but the folder above still lets anybody rename it.
        let renamed = [(Place::Program, program_files()), (Place::Program, program_files()), (Place::Above, games_drive())];
        assert!(!may_hold_task(&renamed));
        // A folder made by hand at the root of C: inherits Modify for every account.
        let by_hand = guard(vec![entry(Holder::Trusted, FULL), entry(Holder::Other, MODIFY)]);
        assert!(!may_hold_task(&[(Place::Program, program_files()), (Place::Program, by_hand), (Place::Above, system_root())]));
    }

    #[test]
    fn one_loose_right_is_enough_to_refuse() {
        for right in [FILE_WRITE_DATA, FILE_APPEND_DATA, FILE_WRITE_EA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, DELETE,
            WRITE_DAC, WRITE_OWNER, GENERIC_ALL, GENERIC_WRITE] {
            let loose = guard(vec![entry(Holder::Trusted, FULL), entry(Holder::Other, READ_EXECUTE | right)]);
            assert!(!sealed(&loose, Place::Program), "{right:#x}");
        }
        // Above, adding a file or a folder replaces nothing; removing, renaming or re-permissioning does.
        for right in [FILE_WRITE_DATA, FILE_APPEND_DATA, FILE_WRITE_ATTRIBUTES, GENERIC_WRITE] {
            assert!(sealed(&guard(vec![entry(Holder::Other, READ_EXECUTE | right)]), Place::Above), "{right:#x}");
        }
        for right in [FILE_DELETE_CHILD, DELETE, WRITE_DAC, WRITE_OWNER, GENERIC_ALL] {
            assert!(!sealed(&guard(vec![entry(Holder::Other, READ_EXECUTE | right)]), Place::Above), "{right:#x}");
        }
        // In the install folder, a right handed down to new files counts too.
        assert!(!sealed(&guard(vec![handed_down(Holder::Other, GENERIC_ALL)]), Place::Program));
        assert!(sealed(&guard(vec![handed_down(Holder::Other, GENERIC_ALL)]), Place::Above));
    }

    #[test]
    fn the_owner_and_the_list_itself_count() {
        // An ordinary account owns the file: it can give itself any right.
        let owned = Guard { owner_trusted: false, ..program_files() };
        assert!(!sealed(&owned, Place::Program));
        assert!(!sealed(&owned, Place::Above));
        // No permission list at all (a FAT drive, a list removed by hand): everybody may do everything.
        assert!(!sealed(&Guard { owner_trusted: true, entries: None }, Place::Program));
        // An entry of a kind this code does not read is never taken as harmless.
        let unknown = Entry { holder: Holder::Other, kind: Kind::Unknown, rights: 0, inherit_only: false };
        assert!(!sealed(&guard(vec![unknown]), Place::Program));
        // A refusal takes rights away; it never makes a folder loose, and never tight by itself.
        let deny = Entry { holder: Holder::Other, kind: Kind::Deny, rights: FULL, inherit_only: false };
        assert!(sealed(&guard(vec![deny, entry(Holder::Trusted, FULL)]), Place::Program));
        assert!(!sealed(&guard(vec![deny, entry(Holder::Other, MODIFY)]), Place::Program));
        // Nothing read, or only the folders above: no task.
        assert!(!may_hold_task(&[]));
        assert!(!may_hold_task(&[(Place::Program, program_files()), (Place::Above, system_root())]));
    }

    #[test]
    fn only_the_three_system_identities_are_trusted() {
        assert_eq!(holder_of(5, &[32, 544]), Holder::Trusted); // Administrators
        assert_eq!(holder_of(5, &[18]), Holder::Trusted); // SYSTEM
        assert_eq!(holder_of(5, &[80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464]), Holder::Trusted);
        assert_eq!(holder_of(3, &[0]), Holder::Owner);
        assert_eq!(holder_of(3, &[4]), Holder::Owner);
        for (authority, parts) in [(5u64, &[32u32, 545][..]), (5, &[11]), (1, &[0]), (5, &[32, 547]),
            (5, &[21, 1, 2, 3, 1001]), (5, &[80, 1, 2, 3, 4, 5]), (15, &[2, 1])] {
            assert_eq!(holder_of(authority, parts), Holder::Other, "{authority} {parts:?}");
        }
    }

    #[test]
    fn a_task_in_a_loose_folder_is_removed() {
        assert_eq!(task_fate(true, true), TaskFate::Keep);
        assert_eq!(task_fate(true, false), TaskFate::Keep);
        assert_eq!(task_fate(false, true), TaskFate::Remove);
        assert_eq!(task_fate(false, false), TaskFate::Absent);
    }
}
