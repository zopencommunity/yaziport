//! z/OS implementation of the `uzers` crate API surface (users/groups
//! queries) over libc getpwuid_r/getgrgid_r/getuid/getegid.
//! Covers the API used by yazi: UsersCache + Users/Groups traits.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::sync::Mutex;

pub fn get_current_uid() -> u32 {
    unsafe { libc::getuid() }
}

pub fn get_current_gid() -> u32 {
    unsafe { libc::getegid() }
}

pub fn get_current_username() -> Option<OsString> {
    let uid = get_current_uid();
    get_user_by_uid(uid).map(|u| u.name)
}

pub fn get_current_groupname() -> Option<OsString> {
    let gid = get_current_gid();
    get_group_by_gid(gid).map(|g| g.name)
}

pub fn get_user_by_uid(uid: u32) -> Option<User> {
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0u8; 4096];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut result);
        if rc != 0 || result.is_null() {
            return None;
        }
        Some(User {
            uid: pwd.pw_uid,
            primary_group: pwd.pw_gid,
            name: OsString::from(OsStr::from_bytes(CStr::from_ptr(pwd.pw_name).to_bytes())),
        })
    }
}

pub fn get_group_by_gid(gid: u32) -> Option<Group> {
    unsafe {
        let mut grp: libc::group = std::mem::zeroed();
        let mut buf = vec![0u8; 4096];
        let mut result: *mut libc::group = std::ptr::null_mut();
        let rc = libc::getgrgid_r(gid, &mut grp, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut result);
        if rc != 0 || result.is_null() {
            return None;
        }
        Some(Group {
            gid: grp.gr_gid,
            name: OsString::from(OsStr::from_bytes(CStr::from_ptr(grp.gr_name).to_bytes())),
        })
    }
}

pub fn get_current_groups() -> Option<Vec<u32>> {
    Some(vec![get_current_gid()])
}

pub use std::ffi::OsString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub uid: u32,
    pub primary_group: u32,
    pub name: OsString,
}

impl User {
    pub fn name(&self) -> &OsStr {
        &self.name
    }
    pub fn uid(&self) -> u32 {
        self.uid
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub gid: u32,
    pub name: OsString,
}

impl Group {
    pub fn name(&self) -> &OsStr {
        &self.name
    }
    pub fn gid(&self) -> u32 {
        self.gid
    }
}

pub trait Users {
    fn get_current_uid(&self) -> u32;
    fn get_current_gid(&self) -> u32;
    fn get_user_by_uid(&self, uid: u32) -> Option<User>;
    fn get_current_username(&self) -> Option<OsString>;
    fn get_current_user(&self) -> Option<User> {
        self.get_user_by_uid(self.get_current_uid())
    }
}

pub trait Groups {
    fn get_current_gid(&self) -> u32;
    fn get_group_by_gid(&self, gid: u32) -> Option<Group>;
    fn get_current_groupname(&self) -> Option<OsString>;
}

#[derive(Default, Debug)]
pub struct UsersCache {
    _lock: Mutex<()>,
}

impl UsersCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Users for UsersCache {
    fn get_current_uid(&self) -> u32 {
        get_current_uid()
    }
    fn get_current_gid(&self) -> u32 {
        get_current_gid()
    }
    fn get_user_by_uid(&self, uid: u32) -> Option<User> {
        get_user_by_uid(uid)
    }
    fn get_current_username(&self) -> Option<OsString> {
        get_current_username()
    }
}

impl Groups for UsersCache {
    fn get_current_gid(&self) -> u32 {
        get_current_gid()
    }
    fn get_group_by_gid(&self, gid: u32) -> Option<Group> {
        get_group_by_gid(gid)
    }
    fn get_current_groupname(&self) -> Option<OsString> {
        get_current_groupname()
    }
}

impl Users for &UsersCache {
    fn get_current_uid(&self) -> u32 {
        get_current_uid()
    }
    fn get_current_gid(&self) -> u32 {
        get_current_gid()
    }
    fn get_user_by_uid(&self, uid: u32) -> Option<User> {
        get_user_by_uid(uid)
    }
    fn get_current_username(&self) -> Option<OsString> {
        get_current_username()
    }
}

impl Groups for &UsersCache {
    fn get_current_gid(&self) -> u32 {
        get_current_gid()
    }
    fn get_group_by_gid(&self, gid: u32) -> Option<Group> {
        get_group_by_gid(gid)
    }
    fn get_current_groupname(&self) -> Option<OsString> {
        get_current_groupname()
    }
}
