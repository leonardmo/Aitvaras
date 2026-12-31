//! Starting a std or Tokio `Command` without Aitvaras's own macOS privacy
//! grants (D31, "No inherited OS permissions").
//!
//! macOS counts a program as the app that started it, so an MCP server or a
//! git hook could use the microphone once the user allowed dictation, and
//! macOS wouldn't ask. Agents start through [`crate::spawn`], which takes care
//! of it. Everything else that runs code from outside Aitvaras and macOS goes
//! through [`disclaim`].

use std::io;
use std::process::Command;

/// Whether a command starts with Aitvaras's environment. `Command` doesn't
/// say, and [`disclaim`] has to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    /// Its own variables on top of Aitvaras's.
    Inherited,
    /// Only its own: it was made with `env_clear`.
    Cleared,
}

/// Makes the program `command` starts responsible for itself, or not start at
/// all. Call it last: what changes in the program, its arguments or its
/// variables afterwards has no effect. For Tokio's `Command`, pass
/// `as_std_mut()`. Does nothing where there are no such grants.
pub fn disclaim(command: &mut Command, environment: Environment) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    return platform::disclaim(command, environment);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (command, environment);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::collections::BTreeMap;
    use std::ffi::{CString, OsStr, OsString, c_char};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    use std::path::Path;

    use super::*;
    use crate::spawn::platform::{Attrs, check, cstring, set_disclaimed};

    /// Everything the start needs, made before the fork: after it, nothing
    /// may be allocated.
    struct Start {
        program: CString,
        attrs: Attrs,
        _strings: Vec<CString>,
        argv: Vec<*const c_char>,
        /// The same through the shell, for a script without a `#!` line.
        script: Vec<*const c_char>,
        envp: Vec<*const c_char>,
    }

    // SAFETY: the pointers lead to `_strings` and to static text, which
    // nothing changes and which live as long as this does.
    unsafe impl Send for Start {}
    // SAFETY: as above; nothing is written after it is made.
    unsafe impl Sync for Start {}

    impl Start {
        /// Replaces this process with the program. Only returns if it can't.
        fn exec(&self) -> io::Error {
            let run = |program: *const c_char, argv: &Vec<*const c_char>| {
                // SAFETY: every pointer is valid, the lists end with a null,
                // and with `POSIX_SPAWN_SETEXEC` this is an exec: a system
                // call, allowed after a fork.
                let code = unsafe {
                    libc::posix_spawn(
                        std::ptr::null_mut(),
                        program,
                        std::ptr::null(),
                        &self.attrs.attr,
                        argv.as_ptr() as *const *mut c_char,
                        self.envp.as_ptr() as *const *mut c_char,
                    )
                };
                match code {
                    // It can't have come back, but must not go on either.
                    0 => libc::EPERM,
                    code => code,
                }
            };
            let mut code = run(self.program.as_ptr(), &self.argv);
            if code == libc::ENOEXEC {
                code = run(c"/bin/sh".as_ptr(), &self.script);
            }
            io::Error::from_raw_os_error(code)
        }
    }

    pub(super) fn disclaim(command: &mut Command, environment: Environment) -> io::Result<()> {
        let mut env: BTreeMap<OsString, OsString> = match environment {
            Environment::Inherited => std::env::vars_os().collect(),
            Environment::Cleared => BTreeMap::new(),
        };
        for (key, value) in command.get_envs() {
            match value {
                Some(value) => env.insert(key.to_owned(), value.to_owned()),
                None => env.remove(key),
            };
        }
        let program = find(
            command.get_program(),
            env.get(OsStr::new("PATH")),
            command.get_current_dir(),
        )?;
        let mut args = vec![cstring(command.get_program().as_bytes())?];
        for arg in command.get_args() {
            args.push(cstring(arg.as_bytes())?);
        }
        let mut vars = Vec::with_capacity(env.len());
        for (key, value) in &env {
            vars.push(cstring(&[key.as_bytes(), b"=", value.as_bytes()].concat())?);
        }
        let list = |of: &[CString]| of.iter().map(|text| text.as_ptr()).collect::<Vec<_>>();
        let end = [std::ptr::null()];
        let argv = [&list(&args)[..], &end].concat();
        let script = [&[c"sh".as_ptr(), program.as_ptr()], &argv[1..]].concat();
        let envp = [&list(&vars)[..], &end].concat();

        let mut attrs = Attrs::new()?;
        /// `POSIX_SPAWN_SETEXEC` of `<spawn.h>`.
        const SETEXEC: libc::c_short = 0x0040;
        // SAFETY: the attributes are initialized and owned by `attrs`.
        check(unsafe { libc::posix_spawnattr_setflags(&mut attrs.attr, SETEXEC) })?;
        set_disclaimed(&mut attrs)?;
        args.append(&mut vars);
        let start = Start {
            program,
            attrs,
            _strings: args,
            argv,
            script,
            envp,
        };
        // SAFETY: the closure runs in the forked child and only makes system
        // calls with what was made before the fork.
        unsafe { command.pre_exec(move || Err(start.exec())) };
        Ok(())
    }

    /// The program's path, as `execvp` finds it.
    fn find(program: &OsStr, path: Option<&OsString>, cwd: Option<&Path>) -> io::Result<CString> {
        if program.as_bytes().contains(&b'/') {
            return cstring(program.as_bytes());
        }
        let path = path.map_or(OsStr::new("/usr/bin:/bin"), OsString::as_os_str);
        let mut refused = None;
        for dir in std::env::split_paths(path) {
            let found = dir.join(program);
            // A relative folder in it counts from where the program starts.
            let looked = cwd.map_or_else(|| found.clone(), |cwd| cwd.join(&found));
            if !looked.is_file() {
                continue;
            }
            let text = cstring(looked.as_os_str().as_bytes())?;
            // SAFETY: `text` ends with a NUL and outlives the call.
            if unsafe { libc::access(text.as_ptr(), libc::X_OK) } == 0 {
                return cstring(found.as_os_str().as_bytes());
            }
            refused = Some(io::ErrorKind::PermissionDenied);
        }
        Err(refused.unwrap_or(io::ErrorKind::NotFound).into())
    }
}
