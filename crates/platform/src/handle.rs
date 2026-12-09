use windows::Win32::Foundation::{CloseHandle, HANDLE};

/// A kernel handle this crate opened and closes on drop.
#[derive(Debug)]
pub(crate) struct OwnedHandle(HANDLE);

impl OwnedHandle {
    /// # Safety
    ///
    /// `handle` must be a valid handle that nothing else closes.
    pub(crate) unsafe fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by `self` (see `new`), so it is closed once.
        // A failure leaves nothing to recover.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle is a process-wide value; any thread may use or close it.
unsafe impl Send for OwnedHandle {}
// SAFETY: as above; the methods only pass the value to thread-safe kernel calls.
unsafe impl Sync for OwnedHandle {}
