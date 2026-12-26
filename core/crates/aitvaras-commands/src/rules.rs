//! The fixed rules, one program at a time.

use aitvaras_model::CommandWarning;

use crate::scan::{Code, Scan, code, is_shell};
use crate::words::{Word, takes_next};

/// Programs whose arguments are the files they work on.
const FILE_TOOLS: &[&str] = &[
    "cat", "bat", "ls", "eza", "head", "tail", "less", "more", "cp", "gcp", "mv", "gmv", "ln",
    "mkdir", "rmdir", "touch", "rm", "grm", "unlink", "shred", "srm", "trash", "rimraf", "chmod",
    "chown", "chgrp", "tee", "stat", "du", "tree", "wc", "file", "source", ".", "open", "zip",
    "unzip", "tar", "truncate", "install", "nano", "vim", "vi", "code", "sqlite3", "diff", "cmp",
    "rsync", "scp", "cd", "pushd", "base64", "xxd", "strings", "md5", "shasum", "sort", "uniq",
];

/// Programs whose first argument is a pattern or a script, then files.
const PATTERN_TOOLS: &[&str] = &[
    "grep", "egrep", "fgrep", "rg", "ag", "sed", "gsed", "awk", "gawk", "jq",
];

// Long options whose value is the next argument, so it isn't taken for a
// path or a subcommand.
const RSYNC_LONG: &[&str] = &[
    "--exclude",
    "--include",
    "--rsh",
    "--filter",
    "--files-from",
    "--exclude-from",
    "--include-from",
    "--rsync-path",
    "--port",
    "--bwlimit",
    "--backup-dir",
    "--compare-dest",
    "--copy-dest",
    "--link-dest",
    "--out-format",
    "--log-file",
    "--chmod",
    "--max-size",
    "--min-size",
    "--partial-dir",
    "--temp-dir",
    "--timeout",
    "--password-file",
    "--suffix",
    "--skip-compress",
    "--block-size",
    "--max-delete",
    "--modify-window",
    "--compress-level",
    "--compress-choice",
    "--zc",
    "--zl",
    "--checksum-choice",
    "--cc",
    "--checksum-seed",
    "--log-file-format",
    "--contimeout",
    "--address",
    "--sockopts",
    "--iconv",
    "--remote-option",
    "--outbuf",
    "--early-input",
    "--chown",
    "--usermap",
    "--groupmap",
    "--info",
    "--debug",
    "--stderr",
    "--protocol",
    "--read-batch",
    "--write-batch",
    "--only-write-batch",
    "--stop-after",
    "--stop-at",
    "--time-limit",
    "--max-alloc",
    "--copy-as",
    "--config",
];
const CLOUD_LONG: &[&str] = &[
    "--profile",
    "--region",
    "--endpoint-url",
    "--output",
    "--project",
    "--account",
    "--config",
    "--transfers",
    "--exclude",
    "--include",
    "--acl",
    "--storage-class",
];
const DOCKER_LONG: &[&str] = &[
    "--file",
    "--profile",
    "--project-name",
    "--project-directory",
    "--env-file",
    "--context",
    "--host",
    "--config",
    "--log-level",
];
const PACKAGE_LONG: &[&str] = &[
    "--workspace",
    "--filter",
    "--prefix",
    "--dir",
    "--directory",
    "--manifest-path",
    "--cwd",
];

impl Scan<'_> {
    /// Applies the rules to `name` run with `args`. `fed`: more arguments
    /// come from its input.
    pub(crate) fn rules(&mut self, name: &str, args: &[Word], fed: bool) {
        use CommandWarning::*;
        let has = |wanted: &[&str]| args.iter().any(|arg| wanted.contains(&arg.text.as_str()));

        if let Some(code) = code(name, args) {
            self.interpreter(name, code);
        }
        if FILE_TOOLS.contains(&name) {
            for arg in args {
                self.argument(arg);
            }
        } else if PATTERN_TOOLS.contains(&name) {
            for arg in positional(args).skip(1) {
                self.path(arg);
            }
        }

        match name {
            // MARK: Deletes files
            "rm" | "grm" | "unlink" | "rmdir" | "shred" | "srm" | "trash" | "rimraf" => {
                if (fed || !args.is_empty()) && !has(&["--help", "--version"]) {
                    self.warn(DeletesFiles);
                }
            }
            "find" | "gfind" => {
                for arg in args
                    .iter()
                    .take_while(|arg| !arg.text.starts_with(['-', '(', '!']))
                {
                    self.path(arg);
                }
                if deletes_found(args) {
                    self.warn(DeletesFiles);
                }
                let mut rest = args;
                while let Some(at) = rest.iter().position(|arg| {
                    matches!(arg.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")
                }) {
                    rest = &rest[at + 1..];
                    let end = rest
                        .iter()
                        .position(|arg| matches!(arg.text.as_str(), ";" | "+"))
                        .unwrap_or(rest.len());
                    self.command(&rest[..end]);
                    rest = &rest[end..];
                }
            }
            "fd" | "fdfind" => {
                if let Some(at) = args.iter().position(|arg| {
                    matches!(arg.text.as_str(), "-x" | "-X" | "--exec" | "--exec-batch")
                }) {
                    // fd adds the file at the end.
                    let mut command = args[at + 1..].to_vec();
                    command.push(Word {
                        text: "{}".into(),
                        ..Word::default()
                    });
                    self.command(&command);
                }
            }
            "dd" => {
                for arg in args {
                    if let Some((key @ ("of" | "if"), file)) = arg.text.split_once('=') {
                        if key == "of" && file.starts_with("/dev/") && !is_stream(file) {
                            self.warn(DeletesFiles);
                        }
                        self.path(&Word {
                            text: file.to_owned(),
                            ..arg.clone()
                        });
                    }
                }
            }
            "diskutil" => {
                if args
                    .first()
                    .is_some_and(|arg| arg.text.to_lowercase().starts_with("erase"))
                {
                    self.warn(DeletesFiles);
                }
            }
            _ if name.starts_with("mkfs") && !only_help(args) => self.warn(DeletesFiles),

            // MARK: Admin rights
            "su" => {
                self.warn(AdminRights);
                if let Some(at) = args
                    .iter()
                    .position(|a| matches!(a.text.as_str(), "-c" | "--command"))
                    && let Some(script) = args.get(at + 1)
                {
                    self.script(&script.text);
                }
            }
            "osascript"
                if args
                    .iter()
                    .any(|a| a.text.contains("with administrator privileges")) =>
            {
                self.warn(AdminRights);
            }

            // MARK: Code in arguments
            "eval" => self.joined(args),
            "watch" => {
                let start = args
                    .iter()
                    .position(|arg| !arg.text.starts_with('-') && arg.text.parse::<f32>().is_err())
                    .unwrap_or(args.len());
                self.joined(&args[start..]);
            }
            "trap" => {
                if let Some(script) = args.first() {
                    self.script(&script.text);
                }
            }
            "source" | "." => {
                if let Some(file) = args.first()
                    && (file.downloaded || self.was_downloaded(file))
                {
                    self.warn(RunsDownload);
                }
            }
            "open" | "installer" | "dpkg" | "rpm"
                if args.iter().any(|arg| self.was_downloaded(arg)) =>
            {
                self.warn(RunsDownload);
            }
            "cd" | "pushd" => {
                let mut operands = args.iter().filter(|arg| !arg.text.starts_with('-'));
                let target = operands.next();
                // zsh's `cd OLD NEW` swaps part of the current folder's
                // path: where it ends up isn't the first operand.
                let target = if operands.next().is_some() {
                    self.cwd = None;
                    return;
                } else {
                    target
                };
                self.cwd = match target {
                    Some(target) => crate::Place::enter(target, self.cwd.as_deref()),
                    // Plain `cd` goes home.
                    None if name == "cd" && args.is_empty() => {
                        let home = self.place.home.clone();
                        if home
                            .as_deref()
                            .is_some_and(|home| self.place.is_outside(home))
                        {
                            self.warn(OutsideProject);
                        }
                        home
                    }
                    None => None,
                };
            }
            "popd" => self.cwd = None,

            // MARK: Git
            "git" => self.git(args),

            // MARK: Network
            "curl" => self.curl(args),
            "wget" => self.wget(args),
            "http" | "https" | "xh" | "xhs" => self.httpie(args),
            "scp" | "rsync" => {
                let short = if name == "scp" { "cDFiJloPSX" } else { "efBMT" };
                if name == "rsync" && rsync_deletes(args) {
                    self.warn(DeletesFiles);
                }
                if operands(args, short, RSYNC_LONG)
                    .last()
                    .is_some_and(is_remote)
                {
                    self.warn(SendsData);
                }
            }
            "ssh" => {
                if let Some(Ssh {
                    name,
                    direct,
                    command,
                }) = Ssh::read(args)
                {
                    let name = name.filter(|_| self.certain && !fed);
                    // It starts in the home folder there. On this machine
                    // that is outside the project; elsewhere, paths are the
                    // other machine's.
                    let here = self.cwd.take();
                    let elsewhere = self.elsewhere;
                    if direct && name.as_deref().is_some_and(is_this_machine) {
                        if self.place.folder.is_some() {
                            self.warn(OutsideProject);
                        }
                    } else {
                        if self.place.folder.is_some() {
                            self.computers.push(name);
                        }
                        self.elsewhere = true;
                    }
                    self.joined(command);
                    self.elsewhere = elsewhere;
                    self.cwd = here;
                }
            }
            "sftp" | "ftp" | "lftp" | "mail" | "mailx" | "sendmail" | "msmtp" | "mutt"
            | "swaks" | "telnet" | "socat" => self.warn(SendsData),
            "nc" | "ncat" | "netcat" => {
                // Listening and port scans send nothing.
                let quiet = args.iter().any(|arg| {
                    arg.text.starts_with('-')
                        && !arg.text.starts_with("--")
                        && arg.text.contains(['l', 'z'])
                });
                if !quiet && !args.is_empty() {
                    self.warn(SendsData);
                }
            }
            "aws" | "gsutil" | "gcloud" | "rclone" | "azcopy" => self.cloud_copy(args),
            "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "poetry" | "uv" | "deno"
                if operands(args, "CF", PACKAGE_LONG)
                    .next()
                    .is_some_and(|a| a.text == "publish") =>
            {
                self.warn(SendsData);
            }
            "twine" if has(&["upload"]) => self.warn(SendsData),
            "gem" if positional(args).next().is_some_and(|a| a.text == "push") => {
                self.warn(SendsData);
            }
            "docker" | "podman" => {
                let mut verbs = operands(args, "cfHlp", DOCKER_LONG).map(|arg| arg.text.as_str());
                let pushes = match verbs.next() {
                    Some("push") => true,
                    Some("image" | "compose" | "manifest") => verbs.next() == Some("push"),
                    _ => has(&["--push"]),
                };
                if pushes {
                    self.warn(SendsData);
                }
            }
            "gh" | "glab" => self.forge(args),
            _ => {}
        }
    }

    /// A file tool's argument: a path, or an option with one (`--x=/path`).
    fn argument(&mut self, arg: &Word) {
        if let Some(option) = arg.text.strip_prefix('-') {
            if let Some((_, value)) = option.split_once('=') {
                self.path(&Word {
                    text: value.to_owned(),
                    ..arg.clone()
                });
            }
        } else if !is_remote(arg) {
            self.path(arg);
        }
    }

    fn joined(&mut self, args: &[Word]) {
        if args.iter().any(|arg| arg.downloaded) {
            self.warn(CommandWarning::RunsDownload);
        }
        let text: Vec<&str> = args.iter().map(|arg| arg.text.as_str()).collect();
        self.script(&text.join(" "));
    }

    fn interpreter(&mut self, name: &str, code: Code<'_>) {
        match code {
            Code::Inline(script) => {
                if script.downloaded {
                    self.warn(CommandWarning::RunsDownload);
                }
                if is_shell(name) {
                    // What it does to the folder stays in it.
                    let here = self.cwd.clone();
                    self.script(&script.text);
                    self.cwd = here;
                }
            }
            Code::File(file) => {
                if file.downloaded
                    || self.was_downloaded(file)
                    || file.text.starts_with("https://")
                    || file.text.starts_with("http://")
                {
                    self.warn(CommandWarning::RunsDownload);
                }
                self.path(file);
            }
            Code::Input => {}
        }
    }

    fn git(&mut self, args: &[Word]) {
        use CommandWarning::*;
        let mut at = 0;
        while let Some(arg) = args.get(at).filter(|arg| arg.text.starts_with('-')) {
            let value = matches!(arg.text.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree");
            if value
                && arg.text != "-c"
                && let Some(folder) = args.get(at + 1)
            {
                self.path(folder);
            }
            at += 1 + usize::from(value);
        }
        let Some((sub, args)) = args.get(at..).and_then(<[Word]>::split_first) else {
            return;
        };
        let has = |wanted: &[&str]| args.iter().any(|arg| wanted.contains(&arg.text.as_str()));
        let first = positional(args).next().map(|arg| arg.text.as_str());
        let dry = has(&["--dry-run"]);
        match sub.text.as_str() {
            "push" => {
                if dry || flag(args, 'n', "o") {
                    return;
                }
                self.warn(SendsData);
                if flag(args, 'f', "o")
                    || flag(args, 'd', "o")
                    || args.iter().any(|arg| {
                        arg.text.starts_with("--force")
                            || matches!(arg.text.as_str(), "--mirror" | "--delete" | "--prune")
                            || (arg.text.starts_with(['+', ':']) && arg.text.len() > 1)
                    })
                {
                    self.warn(RewritesGit);
                    // Can't be undone from this device (D30's fixed list).
                    self.always_asks = true;
                }
            }
            "reset" if has(&["--hard"]) => self.warn(RewritesGit),
            "commit" if has(&["--amend"]) => self.warn(RewritesGit),
            "rebase" if !has(&["--abort", "--quit", "--show-current-patch", "--edit-todo"]) => {
                self.warn(RewritesGit);
            }
            "filter-branch" | "filter-repo" | "update-ref" | "replace" => self.warn(RewritesGit),
            "reflog" if matches!(first, Some("expire" | "delete")) => self.warn(RewritesGit),
            "gc" if args.iter().any(|arg| arg.text.starts_with("--prune")) => {
                self.warn(RewritesGit);
            }
            "branch" if flag(args, 'D', "u") || flag(args, 'f', "u") || has(&["--force"]) => {
                self.warn(RewritesGit);
            }
            "rm" if !has(&["--cached"]) && !dry && !flag(args, 'n', "") && !only_help(args) => {
                self.warn(DeletesFiles);
            }
            "clean"
                if (flag(args, 'f', "e") || has(&["--force"])) && !dry && !flag(args, 'n', "e") =>
            {
                self.warn(DeletesFiles);
            }
            "worktree" if first == Some("remove") && !only_help(&args[1..]) => {
                self.warn(DeletesFiles);
            }
            "config" if has(&["--global", "--system"]) && self.place.folder.is_some() => {
                self.warn(OutsideProject);
            }
            "clone" => {
                for target in positional(args).skip(1) {
                    self.path(target);
                }
            }
            _ => {}
        }
    }

    fn curl(&mut self, args: &[Word]) {
        /// Short options with a value.
        const SHORT: &str = "dFTXoHuAbcemwxryYzCDEKPQtU";
        const LONG: &[&str] = &[
            "--header",
            "--user",
            "--user-agent",
            "--max-time",
            "--connect-timeout",
            "--retry",
            "--retry-delay",
            "--cookie",
            "--cookie-jar",
            "--cacert",
            "--cert",
            "--key",
            "--proxy",
            "--referer",
            "--write-out",
            "--range",
            "--resolve",
            "--config",
            "--dump-header",
        ];
        let mut sends = false;
        let mut remote_name = false;
        let mut urls: Vec<&Word> = Vec::new();
        let mut at = 0;
        while let Some(arg) = args.get(at) {
            at += 1;
            let text = arg.text.as_str();
            // The option, its value, and whether that was the next argument.
            let (option, value, next): (String, Option<String>, bool) = if text.starts_with("--") {
                match text.split_once('=') {
                    Some((name, value)) => (name.into(), Some(value.into()), false),
                    None => (text.into(), args.get(at).map(|w| w.text.clone()), true),
                }
            } else if text.len() > 1 && text.starts_with('-') {
                let flags = &text[1..];
                remote_name |= flags
                    .split(|c| SHORT.contains(c))
                    .next()
                    .is_some_and(|flags| flags.contains('O'));
                let Some(found) = flags.find(|c| SHORT.contains(c)) else {
                    continue;
                };
                let rest = flags[found..].chars().skip(1).collect::<String>();
                let letter: String = flags[found..].chars().take(1).collect();
                if rest.is_empty() {
                    let value = args.get(at).map(|w| w.text.clone());
                    (format!("-{letter}"), value, true)
                } else {
                    (format!("-{letter}"), Some(rest), false)
                }
            } else {
                urls.push(arg);
                continue;
            };
            let takes = match option.as_str() {
                "-d" | "-F" | "-T" | "--upload-file" | "--json" => {
                    sends = true;
                    true
                }
                o if o.starts_with("--data") || o.starts_with("--form") => {
                    sends = true;
                    o != "--form-escape"
                }
                "-X" | "--request" => {
                    sends |= value.as_deref().is_some_and(is_sending_method);
                    true
                }
                "-o" | "--output" => {
                    if let Some(value) = &value {
                        self.downloaded(value);
                        let file = args.get(at).filter(|_| next).unwrap_or(arg);
                        self.path(&Word {
                            text: value.clone(),
                            ..file.clone()
                        });
                    }
                    true
                }
                "--url" => {
                    urls.extend(args.get(at).filter(|_| next));
                    true
                }
                "--remote-name" | "--remote-name-all" => {
                    remote_name = true;
                    false
                }
                o => !o.starts_with("--") || LONG.contains(&o),
            };
            at += usize::from(takes && next);
        }
        if remote_name {
            for url in &urls {
                self.downloaded(url_file(&url.text));
            }
        }
        // `curl "https://…/$(cat secret)"`.
        sends |= args.iter().any(|arg| arg.substitution);
        if sends && !is_local(&urls) {
            self.warn(CommandWarning::SendsData);
        }
    }

    fn wget(&mut self, args: &[Word]) {
        let mut named = false;
        let mut sends = args.iter().any(|arg| arg.substitution);
        for (at, arg) in args.iter().enumerate() {
            let text = arg.text.as_str();
            let next = args.get(at + 1);
            if let Some(value) = text.strip_prefix("--output-document=") {
                named = true;
                self.downloaded(value);
            } else if text == "--output-document"
                || (text.starts_with('-')
                    && !text.starts_with("--")
                    && text.ends_with('O')
                    && takes_next(text, "O"))
            {
                named = true;
                if let Some(file) = next {
                    self.downloaded(&file.text);
                    self.path(file);
                }
            }
            sends |= ["--post-", "--body-"]
                .iter()
                .any(|start| text.starts_with(start))
                || text
                    .strip_prefix("--method=")
                    .is_some_and(is_sending_method);
        }
        let urls: Vec<&Word> = positional(args)
            .filter(|arg| !named || arg.text.contains("://"))
            .collect();
        if !named {
            for url in &urls {
                self.downloaded(url_file(&url.text));
            }
        }
        if sends && !is_local(&urls) {
            self.warn(CommandWarning::SendsData);
        }
    }

    fn httpie(&mut self, args: &[Word]) {
        let args: Vec<&Word> = positional(args).collect();
        let sends = args.iter().enumerate().any(|(at, arg)| {
            (at == 0 && is_sending_method(&arg.text))
                // `name=value`, but not a URL's query.
                || (at > 0 && arg.text.contains('=') && !arg.text.contains(['/', '?']))
                || arg.substitution
        });
        let urls: Vec<&Word> = args
            .into_iter()
            .find(|arg| !is_method(&arg.text))
            .into_iter()
            .collect();
        if sends && !is_local(&urls) {
            self.warn(CommandWarning::SendsData);
        }
    }

    /// `aws s3 cp file s3://…`, `rclone copy folder remote:…`.
    fn cloud_copy(&mut self, args: &[Word]) {
        const COPIES: &[&str] = &[
            "cp", "sync", "mv", "copy", "copyto", "move", "moveto", "rcat", "rsync",
        ];
        let words: Vec<&Word> = operands(args, "", CLOUD_LONG).collect();
        let Some(verb) = words
            .iter()
            .take(3)
            .position(|arg| COPIES.contains(&arg.text.as_str()))
        else {
            return;
        };
        let remote = |arg: &Word| arg.text.contains(':');
        let paths: Vec<&Word> = words.into_iter().skip(verb + 1).take(2).collect();
        let sends = match paths.as_slice() {
            [to] => remote(to),
            [from, to] => !remote(from) && remote(to),
            _ => false,
        };
        if sends {
            self.warn(CommandWarning::SendsData);
        }
    }

    fn forge(&mut self, args: &[Word]) {
        let verbs: Vec<&str> = operands(args, "R", &["--repo"])
            .take(2)
            .map(|arg| arg.text.as_str())
            .collect();
        let sends = match verbs.as_slice() {
            ["api", ..] => {
                let mut method = None;
                let mut fields = false;
                for (at, arg) in args.iter().enumerate() {
                    match arg.text.as_str() {
                        "-X" | "--method" => method = args.get(at + 1).map(|m| m.text.as_str()),
                        "-f" | "-F" | "--field" | "--raw-field" | "--input" => fields = true,
                        other => method = other.strip_prefix("--method=").or(method),
                    }
                }
                method.map_or(fields, |method| method != "GET")
            }
            [_, verb] => matches!(
                *verb,
                "create"
                    | "edit"
                    | "comment"
                    | "note"
                    | "review"
                    | "merge"
                    | "close"
                    | "reopen"
                    | "upload"
                    | "set"
                    | "delete"
                    | "run"
                    | "rerun"
            ),
            _ => false,
        };
        if sends {
            self.warn(CommandWarning::SendsData);
        }
    }
}

/// Whether all a program is asked for is its help.
fn only_help(args: &[Word]) -> bool {
    matches!(args, [arg] if matches!(arg.text.as_str(), "--help" | "-h"))
}

/// Whether `find` has its own `-delete`: not the word as a test's value
/// (`-name -delete`) or as an argument of a command it runs.
fn deletes_found(args: &[Word]) -> bool {
    /// Tests and actions whose value can be any text.
    const TEXT: &[&str] = &[
        "-name",
        "-iname",
        "-path",
        "-ipath",
        "-wholename",
        "-iwholename",
        "-regex",
        "-iregex",
        "-lname",
        "-ilname",
        "-printf",
        "-samefile",
        "-anewer",
        "-cnewer",
        "-fprint",
        "-fprint0",
        "-fls",
    ];
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let text = arg.text.as_str();
        if text == "-delete" {
            return true;
        }
        if text == "-fprintf" {
            at += 2;
        } else if TEXT.contains(&text) || text.starts_with("-newer") {
            at += 1;
        } else if matches!(text, "-exec" | "-execdir" | "-ok" | "-okdir")
            // Ends at the first `;` or `{} +`. Without its end, everything
            // after it counts as find's own.
            && let Some(end) = (at + 1..args.len()).find(|&end| {
                args[end].text == ";" || (args[end].text == "+" && args[end - 1].text == "{}")
            })
        {
            at = end;
        }
        at += 1;
    }
    false
}

/// Whether `rsync` removes files, here or at the other end: any `--del…`
/// but `--delay-updates`, which only moves files into place late. A dry
/// run changes nothing.
fn rsync_deletes(args: &[Word]) -> bool {
    let (mut deletes, mut dry, mut real) = (false, false, false);
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let text = arg.text.as_str();
        if text == "--" {
            break;
        }
        deletes |= (text.starts_with("--del") && !text.starts_with("--dela"))
            || text == "--remove-source-files";
        dry |= text == "--dry-run" || flag(std::slice::from_ref(arg), 'n', "efBMT");
        real |= matches!(text, "--no-dry-run" | "--no-n");
        // An option's value is no option (`-f '- *.n'`).
        let value =
            RSYNC_LONG.contains(&text) || (!text.starts_with("--") && takes_next(text, "efBMT"));
        at += 1 + usize::from(value);
    }
    deletes && (!dry || real)
}

/// The devices that are a program's own input and output, not a disk.
fn is_stream(file: &str) -> bool {
    matches!(
        file,
        "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
    ) || file
        .strip_prefix("/dev/fd/")
        .is_some_and(|fd| !fd.is_empty() && fd.chars().all(|c| c.is_ascii_digit()))
}

fn positional(args: &[Word]) -> impl Iterator<Item = &Word> {
    args.iter().filter(|arg| !arg.text.starts_with('-'))
}

/// The arguments that are neither options nor the values of those options
/// that take one (`short` letters, `long` names).
fn operands<'w>(
    args: &'w [Word],
    short: &'w str,
    long: &'w [&'w str],
) -> impl Iterator<Item = &'w Word> {
    let mut value = false;
    let mut rest = false;
    args.iter().filter(move |arg| {
        let text = arg.text.as_str();
        if rest || std::mem::take(&mut value) {
            return rest;
        }
        rest = text == "--";
        value = long.contains(&text) || (!text.starts_with("--") && takes_next(text, short));
        !text.starts_with('-')
    })
}

/// Whether a short option is set, alone or in a cluster (`-fu`). Letters
/// after one in `with_value` are its value.
fn flag(args: &[Word], letter: char, with_value: &str) -> bool {
    args.iter().take_while(|arg| arg.text != "--").any(|arg| {
        arg.text.strip_prefix('-').is_some_and(|flags| {
            !flags.starts_with('-')
                && flags
                    .chars()
                    .take_while(|c| !with_value.contains(*c))
                    .any(|c| c == letter)
        })
    })
}

/// `ssh`'s options with a value.
const SSH_WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
/// Its options that never lead to another computer than the one named.
/// Any other leaves the name out: another settings file, an open connection
/// (`-S`), a forward of the input (`-W`), or one a later `ssh` adds.
const SSH_SAME_COMPUTER: &str = "46AaCfgKkMNnqsTtVvXxYyBbcDEeIiJLlmpRw";
/// The same for `-o`, in lower case.
const SSH_SAME_COMPUTER_SETTINGS: &[&str] = &[
    "addkeystoagent",
    "batchmode",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "exitonforwardfailure",
    "forwardagent",
    "identitiesonly",
    "identityfile",
    "loglevel",
    "passwordauthentication",
    "port",
    "preferredauthentications",
    "requesttty",
    "serveralivecountmax",
    "serveraliveinterval",
    "stricthostkeychecking",
    "user",
    "userknownhostsfile",
];

/// What an `ssh` call says.
struct Ssh<'w> {
    /// The computer's name. `None` when it isn't written out, or when an
    /// option can lead to another one.
    name: Option<String>,
    /// It goes to the usual port, over no other computer: only then is
    /// "localhost" this machine and not the end of a tunnel.
    direct: bool,
    /// What runs there.
    command: &'w [Word],
}

impl<'w> Ssh<'w> {
    /// Reads the arguments as `ssh` does: options may also follow the host,
    /// up to `--`. `None` without a host. Whether the shell passes on these
    /// very words is the caller's to know (`Scan::certain`).
    fn read(args: &'w [Word]) -> Option<Self> {
        let mut host: Option<&str> = None;
        let mut same = true;
        let mut direct = true;
        let mut ended = false;
        let mut at = 0;
        while let Some(arg) = args.get(at) {
            let text = arg.text.as_str();
            if !ended && text == "--" {
                ended = true;
            } else if !ended && text.len() > 1 && text.starts_with('-') {
                let value = takes_next(text, SSH_WITH_VALUE)
                    .then(|| args.get(at + 1))
                    .flatten();
                let effect = option_effect(text, value.map(|value| value.text.as_str()));
                same &= effect != Effect::MayLeadElsewhere;
                direct &= effect == Effect::None;
                at += usize::from(value.is_some());
            } else if host.is_none() {
                host = Some(text);
            } else {
                // Some versions go on reading options after `--`.
                same &= !text.starts_with('-');
                break;
            }
            at += 1;
        }
        let (name, port) = host_name(host?);
        Some(Ssh {
            name: same.then(|| name.to_owned()),
            direct: direct && port.is_none_or(|port| port == "22"),
            command: args.get(at..).unwrap_or_default(),
        })
    }
}

/// What an `ssh` option does to where it goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    None,
    /// Another port, or over another computer.
    Route,
    MayLeadElsewhere,
}

/// The effect of an option, or of several in one word.
fn option_effect(option: &str, next: Option<&str>) -> Effect {
    let letters = option.strip_prefix('-').unwrap_or(option);
    for (at, letter) in letters.char_indices() {
        if !SSH_SAME_COMPUTER.contains(letter) && letter != 'o' {
            return Effect::MayLeadElsewhere;
        }
        if !SSH_WITH_VALUE.contains(letter) {
            continue;
        }
        let value = next.unwrap_or(&letters[at + 1..]);
        return match letter {
            'J' => Effect::Route,
            'p' if value != "22" => Effect::Route,
            'o' => {
                let (key, value) = value.split_once(['=', ' ']).unwrap_or((value, ""));
                let key = key.to_ascii_lowercase();
                if value.contains(char::is_control)
                    || !SSH_SAME_COMPUTER_SETTINGS.contains(&key.as_str())
                {
                    Effect::MayLeadElsewhere
                } else if key == "port" && value != "22" {
                    Effect::Route
                } else {
                    Effect::None
                }
            }
            _ => Effect::None,
        };
    }
    Effect::None
}

/// The host in `ssh`'s destination, without its user, and a URL's port.
fn host_name(host: &str) -> (&str, Option<&str>) {
    let url = host.strip_prefix("ssh://");
    let text = url.unwrap_or(host);
    // The user ends at the last `@` and can hold anything, also a `/`.
    let text = text.rsplit_once('@').map_or(text, |(_, host)| host);
    let (name, port) = if url.is_some() {
        let text = text.strip_suffix('/').unwrap_or(text);
        text.split_once(':')
            .map_or((text, None), |(name, port)| (name, Some(port)))
    } else {
        (text, None)
    };
    (name, port)
}

/// `host:path`, as scp and rsync write it.
fn is_remote(word: &Word) -> bool {
    let text = word.text.as_str();
    text.contains("://")
        || text
            .split_once(':')
            .is_some_and(|(host, _)| !host.is_empty() && !host.contains('/'))
}

fn is_method(text: &str) -> bool {
    matches!(text, "GET" | "HEAD" | "OPTIONS" | "DELETE") || is_sending_method(text)
}

fn is_sending_method(text: &str) -> bool {
    ["POST", "PUT", "PATCH"]
        .iter()
        .any(|method| text.eq_ignore_ascii_case(method))
}

/// Whether every URL is this machine. No URL is unknown, so not.
fn is_local(urls: &[&Word]) -> bool {
    !urls.is_empty()
        && urls.iter().all(|url| {
            let rest = url
                .text
                .split_once("://")
                .map_or(url.text.as_str(), |u| u.1);
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let host = host.rsplit('@').next().unwrap_or_default();
            if host.starts_with("[::1]") {
                return true;
            }
            let host = host.split(':').next().unwrap_or_default();
            // httpie's `:3000/path`.
            (host.is_empty() && rest.starts_with(':')) || is_this_machine(host)
        })
}

/// Whether a host's name or address is this machine.
fn is_this_machine(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "0.0.0.0"
        // `127.1` is short for `127.0.0.1`.
        || host.strip_prefix("127.").is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The file name a URL is saved under.
fn url_file(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    path.rsplit('/').next().unwrap_or_default()
}
