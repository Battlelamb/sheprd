//! Who a pipe belongs to. Pipe names live in a namespace every local user
//! shares, so a server restricts its pipe to the user it runs as and a client
//! checks the pipe it reached is owned by that same user before sending
//! anything.
//!
//! Neither the standard library nor `interprocess` reads a token's user or a
//! kernel object's owner, so both go through `windows-sys`. Each `unsafe`
//! block is kept to the one call that needs it.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle},
    ptr,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HLOCAL, LocalFree},
    Security::{
        Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT},
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_INFORMATION_CLASS,
        TOKEN_MANDATORY_LABEL, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel,
        TokenOwner, TokenUser,
    },
    System::{
        IO::CancelIoEx,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// Memory the system allocated for an out parameter, freed with `LocalFree`.
struct Local(HLOCAL);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a call documented to allocate it
            // with `LocalAlloc`, and this guard is its only owner.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// `sid` in its string form, such as `S-1-5-21-…`, which SDDL takes.
///
/// # Safety
///
/// `sid` must point to a valid SID that outlives the call.
unsafe fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: the caller guarantees `sid`; `text` is a live out pointer.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = Local(text.cast());
    let wide = text.0.cast::<u16>().cast_const();
    // SAFETY: on success `text` is a NUL-terminated wide string the guard
    // above keeps alive until this function returns.
    let len = (0..).take_while(|&i| unsafe { *wide.add(i) } != 0).count();
    // SAFETY: the `len` units before the terminator were just read.
    let units = unsafe { std::slice::from_raw_parts(wide, len) };
    // A SID string is ASCII; anything else is not one.
    String::from_utf16(units).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// The SID of the user this process runs as. A process token's user never
/// changes, so it is read once and kept.
pub fn user_sid() -> io::Result<String> {
    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid.clone());
    }
    let sid = read_user_sid()?;
    Ok(SID.get_or_init(|| sid).clone())
}

/// The SID a kernel object this process creates without naming an owner
/// gets as its owner: the token's default owner. It is the user, except for a
/// full administrator token (UAC off, or the built-in Administrator), whose
/// default owner is the `Administrators` group. A token's default owner is
/// set at logon and only a group the token holds may stand for it, so it is
/// read once and kept.
pub(crate) fn default_owner_sid() -> io::Result<String> {
    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid.clone());
    }
    let sid = read_default_owner_sid()?;
    Ok(SID.get_or_init(|| sid).clone())
}

fn read_user_sid() -> io::Result<String> {
    let buffer = token_information(TokenUser)?;
    // SAFETY: on success the buffer starts with a `TOKEN_USER` whose SID
    // points into the same buffer, which lives until this function returns.
    unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        sid_string(user.User.Sid)
    }
}

fn read_default_owner_sid() -> io::Result<String> {
    let buffer = token_information(TokenOwner)?;
    // SAFETY: the buffer starts with a `TOKEN_OWNER` whose SID points into
    // the same buffer, which lives until this function returns.
    unsafe {
        let owner = &*buffer.as_ptr().cast::<TOKEN_OWNER>();
        sid_string(owner.Owner)
    }
}

/// This process's mandatory integrity level, as the last sub-authority of its
/// label SID: `0x1000` low, `0x2000` medium, `0x3000` high.
pub(crate) fn integrity_rid() -> io::Result<u32> {
    let buffer = token_information(TokenIntegrityLevel)?;
    // SAFETY: on success the buffer starts with a `TOKEN_MANDATORY_LABEL`
    // whose SID points into the same buffer, alive for this block. The count
    // is checked before the last sub-authority is read, so its index is valid.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        let last = u32::from(count)
            .checked_sub(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(*GetSidSubAuthority(sid, last))
    }
}

/// One class of this process token's information, in `u64` units so the
/// buffer is aligned for the structure and SID the system writes into it.
fn token_information(class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    let mut raw: HANDLE = ptr::null_mut();
    // SAFETY: the current-process pseudo handle needs no closing, and `raw`
    // is a live out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success `raw` is a token handle this function now owns.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut needed = 0;
    // SAFETY: a null buffer of length zero only asks for the size needed.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(8).max(1)];
    let len = u32::try_from(buffer.len() * 8).map_err(|_| io::ErrorKind::InvalidData)?;
    // SAFETY: `buffer` is writable for `len` bytes and outlives the call.
    let filled = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            len,
            &mut needed,
        )
    };
    if filled == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(buffer)
}

/// The SID of the user who owns the kernel object behind `handle`. The
/// handle must allow `READ_CONTROL`, which a pipe opened for reading does.
pub fn owner_sid(handle: BorrowedHandle<'_>) -> io::Result<String> {
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is borrowed for the call; the out pointers are live,
    // and the parts not asked for are passed as null as documented.
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = Local(descriptor);
    if owner.is_null() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: `owner` points into the descriptor the guard keeps alive.
    let sid = unsafe { sid_string(owner) };
    drop(descriptor);
    sid
}

/// Cancels any pending I/O issued by this process on `handle` (such as a
/// blocked synchronous named-pipe write when a peer stops reading).
pub(super) fn cancel_io(handle: BorrowedHandle<'_>) {
    // SAFETY: `handle` is borrowed for the duration of the call, and a null
    // `OVERLAPPED` pointer cancels every pending operation on that handle.
    unsafe {
        CancelIoEx(handle.as_raw_handle(), ptr::null());
    }
}
