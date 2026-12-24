#[cfg(unix)]
use std::ffi::{c_void, CString};

/// Thin, zero-dependency dynamic shared library loader backed by `libc::dlopen` on Unix.
pub struct DynLib {
    #[cfg(unix)]
    handle: *mut c_void,
    name: String,
}

unsafe impl Send for DynLib {}
unsafe impl Sync for DynLib {}

impl DynLib {
    /// Try opening each candidate SONAME in order and return the first that succeeds.
    pub fn open_first(candidates: &[&str]) -> Result<Self, String> {
        let mut errors = Vec::new();
        for &name in candidates {
            match Self::open(name) {
                Ok(lib) => return Ok(lib),
                Err(err) => errors.push(format!("{name}: {err}")),
            }
        }
        Err(format!("failed to load any candidate: {}", errors.join("; ")))
    }

    #[cfg(unix)]
    pub fn open(name: &str) -> Result<Self, String> {
        let cname = CString::new(name).map_err(|_| "invalid library name".to_string())?;
        let handle = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            let err = unsafe {
                let ptr = libc::dlerror();
                if ptr.is_null() {
                    "dlopen returned null".to_string()
                } else {
                    std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
                }
            };
            return Err(err);
        }
        Ok(Self {
            handle,
            name: name.to_string(),
        })
    }

    #[cfg(not(unix))]
    pub fn open(name: &str) -> Result<Self, String> {
        Err(format!(
            "dynamic POSIX library loading is unsupported on this platform ({name})"
        ))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    #[cfg(unix)]
    pub unsafe fn symbol<T: Copy>(&self, sym: &str) -> Result<T, String> {
        if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
            return Err(format!(
                "invalid symbol pointer type size ({}) for '{sym}'",
                std::mem::size_of::<T>()
            ));
        }
        let csym = CString::new(sym).map_err(|_| format!("invalid symbol name: {sym}"))?;
        let ptr = libc::dlsym(self.handle, csym.as_ptr());
        if ptr.is_null() {
            return Err(format!("missing symbol '{sym}' in {}", self.name));
        }
        Ok(std::mem::transmute_copy(&ptr))
    }

    #[cfg(not(unix))]
    pub unsafe fn symbol<T: Copy>(&self, sym: &str) -> Result<T, String> {
        Err(format!("missing symbol '{sym}' in {}", self.name))
    }
}

impl Drop for DynLib {
    fn drop(&mut self) {
        #[cfg(unix)]
        if !self.handle.is_null() {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_nonexistent_library_returns_error() {
        let res = DynLib::open_first(&[
            "libpiulink_definitely_missing_1.so.99",
            "libpiulink_definitely_missing_2.so.99",
        ]);
        assert!(res.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn open_libc_and_resolve_strlen() {
        let lib = DynLib::open_first(&["libc.so.6", "libc.so"]).expect("libc");
        let strlen_fn: unsafe extern "C" fn(*const libc::c_char) -> libc::size_t =
            unsafe { lib.symbol("strlen").expect("strlen") };
        let s = CString::new("piulink").unwrap();
        let len = unsafe { strlen_fn(s.as_ptr()) };
        assert_eq!(len, 7);
    }
}
