//! Host hypervisor pieces that need no app: Virtualization.framework
//! configuration on macOS and QEMU/KVM processes on Linux.

#[cfg(target_os = "macos")]
pub mod apple;
#[cfg(target_os = "linux")]
pub mod kvm;
