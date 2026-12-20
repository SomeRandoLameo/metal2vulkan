//! The few operating-system calls of the runtime that differ between Unix and Windows.
//!
//! Everything here has one signature on both families: the page size, anonymous pages, the host
//! clocks, thread identity and the descriptor types of `std::os::fd`. On Windows there are no
//! descriptors, no dma-bufs and no `mmap`; the descriptor types exist so that the code that
//! handles them compiles, and no value of them is ever made, because the extensions that hand
//! them out (`VK_KHR_external_memory_fd`, `VK_EXT_external_memory_dma_buf`) do not exist there.

use std::ptr::NonNull;

/// The host's page size, `None` where it cannot be asked.
pub(crate) fn host_page() -> Option<u64> {
    #[cfg(unix)]
    {
        // SAFETY: `sysconf` reads a system constant.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        u64::try_from(page).ok().filter(|&page| page > 0)
    }
    #[cfg(windows)]
    {
        win::page_size()
    }
}

/// `length` bytes of new anonymous private pages, readable and writable and read as zero; `None`
/// where the system maps none.
pub(crate) fn map_anonymous(length: u64) -> Option<NonNull<u8>> {
    let bytes = usize::try_from(length).ok()?;
    #[cfg(unix)]
    {
        // SAFETY: a new private anonymous mapping, at an address the kernel picks.
        let pointer = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            )
        };
        if pointer == libc::MAP_FAILED {
            return None;
        }
        NonNull::new(pointer.cast())
    }
    #[cfg(windows)]
    {
        win::reserve(bytes)
    }
}

/// Unmaps the `length` bytes [`map_anonymous`] mapped at `pointer`.
///
/// # Safety
///
/// `pointer` and `length` are what one call of [`map_anonymous`] answered and took, which
/// nothing uses any more, and which is unmapped once.
pub(crate) unsafe fn unmap(pointer: NonNull<u8>, length: u64) {
    #[cfg(unix)]
    {
        // SAFETY: the caller's.
        unsafe { libc::munmap(pointer.as_ptr().cast(), length as usize) };
    }
    #[cfg(windows)]
    {
        let _ = length;
        // SAFETY: the caller's.
        unsafe { win::release(pointer) };
    }
}

/// The CPU time the calling thread has used, in nanoseconds; `None` where it cannot be read.
pub(crate) fn thread_cpu_nanos() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a valid timespec for the call to fill.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) } != 0 {
            return None;
        }
        Some(u64::try_from(now.tv_sec).ok()? * 1_000_000_000 + u64::try_from(now.tv_nsec).ok()?)
    }
    #[cfg(windows)]
    {
        win::thread_cpu_nanos()
    }
}

/// The descriptor types of `std::os::fd` where the host has descriptors, and stand-ins with the
/// same names and methods where it has none (Windows), which no code ever makes a value of.
pub(crate) mod fd {
    #[cfg(unix)]
    pub(crate) use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};

    #[cfg(not(unix))]
    pub(crate) use none::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};

    /// The stand-ins.
    #[cfg(not(unix))]
    mod none {
        use std::marker::PhantomData;

        /// A raw descriptor number.
        pub(crate) type RawFd = i32;

        /// An owned descriptor: never made on this host.
        #[derive(Debug)]
        pub(crate) struct OwnedFd(());

        /// A borrowed descriptor: never made on this host.
        #[derive(Clone, Copy, Debug)]
        pub(crate) struct BorrowedFd<'a>(PhantomData<&'a ()>);

        /// Borrowing of a descriptor.
        pub(crate) trait AsFd {
            /// Borrows the descriptor.
            fn as_fd(&self) -> BorrowedFd<'_>;
        }

        /// Its number.
        pub(crate) trait AsRawFd {
            /// The descriptor's number.
            fn as_raw_fd(&self) -> RawFd;
        }

        /// Making a descriptor of a number.
        pub(crate) trait FromRawFd {
            /// Owns the descriptor `fd`.
            ///
            /// # Safety
            ///
            /// No host of this build has descriptors: never called.
            unsafe fn from_raw_fd(fd: RawFd) -> Self;
        }

        /// Giving up a descriptor's ownership.
        pub(crate) trait IntoRawFd {
            /// The descriptor's number, no longer closed on drop.
            fn into_raw_fd(self) -> RawFd;
        }

        impl OwnedFd {
            /// Duplicates the descriptor: refused on this host.
            pub(crate) fn try_clone(&self) -> std::io::Result<OwnedFd> {
                Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
            }
        }

        impl BorrowedFd<'_> {
            /// Duplicates the descriptor: refused on this host.
            pub(crate) fn try_clone_to_owned(&self) -> std::io::Result<OwnedFd> {
                Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
            }
        }

        impl AsFd for OwnedFd {
            fn as_fd(&self) -> BorrowedFd<'_> {
                BorrowedFd(PhantomData)
            }
        }
        impl AsRawFd for OwnedFd {
            fn as_raw_fd(&self) -> RawFd {
                -1
            }
        }
        impl AsRawFd for BorrowedFd<'_> {
            fn as_raw_fd(&self) -> RawFd {
                -1
            }
        }
        impl FromRawFd for OwnedFd {
            unsafe fn from_raw_fd(_fd: RawFd) -> Self {
                OwnedFd(())
            }
        }
        impl IntoRawFd for OwnedFd {
            fn into_raw_fd(self) -> RawFd {
                -1
            }
        }
        impl<T: AsFd + ?Sized> AsFd for std::sync::Arc<T> {
            fn as_fd(&self) -> BorrowedFd<'_> {
                (**self).as_fd()
            }
        }
    }
}

/// The Win32 calls, declared here so that the runtime takes no crate for them.
#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    /// `SYSTEM_INFO`, whose first field is a union of a word and two halves.
    #[repr(C)]
    struct SystemInfo {
        /// `wProcessorArchitecture` and `wReserved`, as one word.
        processor: u32,
        /// `dwPageSize`.
        page_size: u32,
        /// The fields after it, of which none is read.
        rest: [usize; 8],
    }

    /// `FILETIME`: 100 ns ticks since 1601, or a duration in them.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        /// The low half.
        low: u32,
        /// The high half.
        high: u32,
    }

    // `kernel32.dll`, which every process has.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemInfo(info: *mut SystemInfo);
        fn VirtualAlloc(address: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
        fn VirtualFree(address: *mut c_void, size: usize, kind: u32) -> i32;
        fn GetCurrentThread() -> *mut c_void;
        fn GetThreadTimes(
            thread: *mut c_void,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    /// `MEM_COMMIT | MEM_RESERVE`.
    const COMMIT_RESERVE: u32 = 0x3000;
    /// `MEM_RELEASE`.
    const RELEASE: u32 = 0x8000;
    /// `PAGE_READWRITE`.
    const READ_WRITE: u32 = 0x04;

    /// The page size.
    pub(super) fn page_size() -> Option<u64> {
        let mut info = SystemInfo {
            processor: 0,
            page_size: 0,
            rest: [0; 8],
        };
        // SAFETY: `info` is at least as large as the `SYSTEM_INFO` the call fills.
        unsafe { GetSystemInfo(&mut info) };
        Some(u64::from(info.page_size)).filter(|&page| page > 0)
    }

    /// New zeroed read-write pages.
    pub(super) fn reserve(bytes: usize) -> Option<NonNull<u8>> {
        // SAFETY: a new allocation at an address the system picks.
        let pointer =
            unsafe { VirtualAlloc(std::ptr::null_mut(), bytes, COMMIT_RESERVE, READ_WRITE) };
        NonNull::new(pointer.cast())
    }

    /// Releases pages [`reserve`] made.
    ///
    /// # Safety
    ///
    /// `pointer` is a [`reserve`]d allocation, not used any more.
    pub(super) unsafe fn release(pointer: NonNull<u8>) {
        // SAFETY: the caller's; `MEM_RELEASE` takes size 0 and the allocation's base.
        unsafe { VirtualFree(pointer.as_ptr().cast(), 0, RELEASE) };
    }

    /// The calling thread's kernel and user time.
    pub(super) fn thread_cpu_nanos() -> Option<u64> {
        let mut times = [FileTime::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: the four are valid `FILETIME`s for the call to fill.
        let done = unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) };
        let ticks = |time: FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
        (done != 0).then(|| (ticks(*kernel) + ticks(*user)) * 100)
    }
}
