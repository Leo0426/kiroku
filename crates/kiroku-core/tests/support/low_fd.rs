/// Run this test in an isolated process with the macOS launch service's soft limit.
pub fn run_in_child(name: &str) -> bool {
    use std::{os::unix::process::CommandExt, process::Command};

    const CHILD: &str = "KIROKU_TEST_LOW_FD_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1");
        // Only lower the test child's soft limit before exec; parallel tests are unaffected.
        unsafe {
            command.pre_exec(|| {
                let mut limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                limit.rlim_cur = limit.rlim_cur.min(256);
                if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        assert!(command.status().unwrap().success());
        return true;
    }

    false
}
