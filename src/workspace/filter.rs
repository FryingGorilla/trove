//! Calls to the kernel that nothing in the workspace needs, switched off for
//! good before anything runs there. The kernel of an old phone has mistakes in
//! it, and these are the usual ways to them.
use std::io::{Error, Result};

use libc::{c_long, sock_filter};

#[cfg(target_arch = "aarch64")]
const MACHINE: u32 = 0xC000_00B7;
#[cfg(target_arch = "x86_64")]
const MACHINE: u32 = 0xC000_003E;

/// Refused outright: mounting, namespaces, modules, clocks, keys, looking into
/// other processes, and what has let programs become root before.
const REFUSED: &[c_long] = &[
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_kcmp,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_kexec_load,
    libc::SYS_reboot,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_acct,
    libc::SYS_quotactl,
    libc::SYS_syslog,
    libc::SYS_settimeofday,
    libc::SYS_clock_settime,
    libc::SYS_clock_adjtime,
    libc::SYS_adjtimex,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_personality,
    libc::SYS_open_by_handle_at,
    libc::SYS_name_to_handle_at,
    libc::SYS_lookup_dcookie,
    libc::SYS_vhangup,
    libc::SYS_fanotify_init,
    libc::SYS_migrate_pages,
    libc::SYS_move_pages,
    libc::SYS_mbind,
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
];

/// Offsets in what the filter is shown: the call, the machine, the arguments.
const CALL: u32 = 0;
const ARCH: u32 = 4;
const fn argument(n: u32) -> u32 {
    16 + 8 * n
}

const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
const fn refuse(errno: i32) -> u32 {
    libc::SECCOMP_RET_ERRNO | errno as u32
}

fn step(code: u32, k: u32, jt: u8, jf: u8) -> sock_filter {
    let code = code as u16;
    sock_filter { code, jt, jf, k }
}
fn load(offset: u32) -> sock_filter {
    step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset, 0, 0)
}
/// Goes on `then` steps further if equal, or else `or` steps.
fn equal(value: u32, then: u8, or: u8) -> sock_filter {
    step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, value, then, or)
}
fn any_of(bits: u32, then: u8, or: u8) -> sock_filter {
    step(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, bits, then, or)
}
fn end(with: u32) -> sock_filter {
    step(libc::BPF_RET | libc::BPF_K, with, 0, 0)
}

fn program() -> Vec<sock_filter> {
    let mut program = vec![
        // Calls made the 32-bit way have other numbers.
        load(ARCH),
        equal(MACHINE, 1, 0),
        end(refuse(libc::ENOSYS)),
        load(CALL),
    ];
    #[cfg(target_arch = "x86_64")]
    program.extend([
        step(
            libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K,
            0x4000_0000,
            0,
            1,
        ),
        end(refuse(libc::ENOSYS)),
    ]);
    for call in REFUSED {
        program.extend([equal(*call as u32, 0, 1), end(refuse(libc::EPERM))]);
    }
    // A process may not start in namespaces of its own. What clone3 is asked
    // cannot be seen from here; without it, programs use clone.
    let spaces = libc::CLONE_NEWNS
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUSER
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWNET
        | libc::CLONE_NEWCGROUP;
    program.extend([
        equal(libc::SYS_clone3 as u32, 0, 1),
        end(refuse(libc::ENOSYS)),
        equal(libc::SYS_clone as u32, 0, 4),
        load(argument(0)),
        any_of(spaces as u32, 0, 1),
        end(refuse(libc::EPERM)),
        end(ALLOW),
        // Sockets: between programs, and plain TCP and UDP. Of the rest only
        // what lists the network's devices.
        equal(libc::SYS_socket as u32, 0, 13),
        load(argument(0)),
        equal(libc::AF_UNIX as u32, 9, 0),
        equal(libc::AF_INET as u32, 4, 0),
        equal(libc::AF_INET6 as u32, 3, 0),
        equal(libc::AF_NETLINK as u32, 0, 7),
        load(argument(2)),
        equal(libc::NETLINK_ROUTE as u32, 4, 5),
        load(argument(1)),
        step(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0xF, 0, 0),
        equal(libc::SOCK_STREAM as u32, 1, 0),
        equal(libc::SOCK_DGRAM as u32, 0, 1),
        end(ALLOW),
        end(refuse(libc::EAFNOSUPPORT)),
        end(ALLOW),
    ]);
    program
}

fn done(result: libc::c_int) -> Result<()> {
    match result {
        0 => Ok(()),
        _ => Err(Error::last_os_error()),
    }
}

/// Switches them off for this process and all that it starts.
pub fn close_off() -> Result<()> {
    let mut steps = program();
    install(&mut steps)
}

/// On arm64 and x86-64, cut off the syscall table just before memfd_create.
/// A little stricter than Linux 3.18. Applies only to this test thread and
/// its children, in addition to the real workspace filter.
#[cfg(test)]
pub(super) fn old_kernel() {
    install(&mut [
        load(CALL),
        step(
            libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K,
            libc::SYS_memfd_create as u32,
            0,
            1,
        ),
        end(refuse(libc::ENOSYS)),
        end(ALLOW),
    ])
    .unwrap();
}

/// Makes no memory of its own: also used between fork and exec.
fn install(steps: &mut [sock_filter]) -> Result<()> {
    let program = libc::sock_fprog {
        len: steps.len() as u16,
        filter: steps.as_mut_ptr(),
    };
    // SAFETY: calls that only change this process. The kernel copies the
    // program, which outlives them.
    unsafe {
        done(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        done(libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &raw const program,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;

    use super::*;

    /// Whether the call is refused with this error, in a process of its own.
    fn refused(errno: i32, call: impl Fn() -> c_long + Send + Sync + 'static) -> bool {
        let mut steps = program();
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 0"]);
        // SAFETY: nothing here takes memory or a lock after the fork.
        unsafe {
            command.pre_exec(move || {
                install(&mut steps)?;
                match call() {
                    -1 if Error::last_os_error().raw_os_error() == Some(errno) => Ok(()),
                    _ => Err(Error::from_raw_os_error(libc::EDOM)),
                }
            });
        }
        command.status().is_ok_and(|s| s.success())
    }

    fn socket(family: i32, kind: i32, protocol: i32) -> impl Fn() -> c_long + Send + Sync {
        // SAFETY: a plain call.
        move || unsafe { libc::syscall(libc::SYS_socket, family, kind, protocol) }
    }

    #[test]
    fn what_nobody_needs_is_refused() {
        // SAFETY: plain calls, of which none may succeed.
        unsafe {
            assert!(refused(libc::EPERM, || libc::syscall(
                libc::SYS_unshare,
                libc::CLONE_NEWUSER
            )));
            assert!(refused(libc::EPERM, || libc::syscall(
                libc::SYS_ptrace,
                0,
                0,
                0,
                0
            )));
            assert!(refused(libc::EPERM, || libc::syscall(
                libc::SYS_clone,
                libc::CLONE_NEWUSER | libc::SIGCHLD,
                0,
                0,
                0,
                0
            )));
            assert!(refused(libc::ENOSYS, || libc::syscall(
                libc::SYS_clone3,
                0,
                0
            )));
        }
        let odd = libc::EAFNOSUPPORT;
        assert!(refused(odd, socket(libc::AF_PACKET, libc::SOCK_RAW, 0)));
        assert!(refused(odd, socket(libc::AF_ALG, libc::SOCK_SEQPACKET, 0)));
        assert!(refused(odd, socket(libc::AF_INET, libc::SOCK_RAW, 1)));
        assert!(refused(odd, socket(libc::AF_NETLINK, libc::SOCK_RAW, 12)));
        // And what programs do need still works.
        for (family, kind) in [
            (libc::AF_UNIX, libc::SOCK_SEQPACKET),
            (libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC),
            (libc::AF_INET, libc::SOCK_DGRAM),
            (libc::AF_NETLINK, libc::SOCK_RAW),
        ] {
            assert!(!refused(odd, socket(family, kind, 0)), "{family}");
        }
    }
}
