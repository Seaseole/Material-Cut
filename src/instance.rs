//! One editor at a time.
//!
//! Two copies of the app can open the same project and overwrite each other's saves:
//! the last one to save wins and the other's work is gone without a message. A named
//! mutex prevents that, and it is the right primitive because the OS releases it when
//! the process dies - there is no stale lock file to clean up after a crash.
//!
//! The mutex name is the one the installer already checks
//! (`AppMutex=MaterialCutSingleInstance` in `installer/material-cut.iss`), which until
//! now was looking for a mutex that nothing created. Creating it here also makes
//! setup's "close the running app before upgrading" check work.

/// Held for the life of the process; dropping it releases the lock.
pub struct InstanceGuard {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

/// The mutex name, shared with the installer.
const MUTEX_NAME: &str = "MaterialCutSingleInstance";

/// Try to become the only running instance.
///
/// `None` means another instance already holds the lock and this one should exit.
pub fn acquire() -> Option<InstanceGuard> {
    acquire_named(MUTEX_NAME)
}

#[cfg(windows)]
fn acquire_named(name: &str) -> Option<InstanceGuard> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);

    // SAFETY: `wide` is a NUL-terminated UTF-16 buffer that outlives the call, and a
    // null security descriptor asks for the default one. The returned handle is either
    // null (checked below) or a valid kernel handle, closed exactly once in `Drop`.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        // Fail open: a machine that refuses the mutex should still be able to run the
        // app, just without the protection.
        tracing::warn!("Could not create the single-instance mutex; continuing unprotected");
        return Some(InstanceGuard { handle });
    }

    // SAFETY: GetLastError reads thread-local state and takes no pointer. It is called
    // immediately after CreateMutexW, with no other Win32 call in between.
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_running {
        // SAFETY: `handle` came from CreateMutexW above and is closed exactly once.
        unsafe { CloseHandle(handle) };
        return None;
    }

    Some(InstanceGuard { handle })
}

/// Single-instance enforcement is Windows-only for now.
///
/// Every shipped build is Windows (see `installer/`), and the OS-managed mutex is what
/// makes this safe after a crash. A lock file on other platforms would need stale-lock
/// recovery to avoid locking users out of their own app, which is worse than no guard.
#[cfg(not(windows))]
fn acquire_named(_name: &str) -> Option<InstanceGuard> {
    Some(InstanceGuard {})
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.handle.is_null() {
            // SAFETY: the handle was returned by CreateMutexW and is closed here once;
            // `Drop` cannot run twice, and the null case is excluded.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_second_instance_is_refused_while_the_first_holds_the_lock() {
        // A private name keeps this from colliding with a running copy of the app.
        let name = format!("MaterialCutSingleInstanceTest-{}", std::process::id());

        let first = acquire_named(&name).expect("first acquire should succeed");
        assert!(
            acquire_named(&name).is_none(),
            "a second instance must be refused"
        );

        // Once the first guard is released the name is free again.
        drop(first);
        let third = acquire_named(&name).expect("the lock should be available again");
        drop(third);
    }
}
