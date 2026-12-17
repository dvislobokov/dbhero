//! zed-async-tar 0.5.0-zed only calls set(path, name, value).
//! xattr 0.2.3 references libc::ENOATTR, removed on Linux in libc 0.2.190.
pub use xattr_current::set;
