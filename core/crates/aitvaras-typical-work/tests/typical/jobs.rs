//! Typical jobs in Auto (#699): each has to get done with no more approval
//! cards than `limits.json` allows it.
//!
//! The agent is scripted, everything else is what ships: the launcher, the
//! sandbox, the policy, the reviewer's run and the tool gateway. The reviewer
//! lets everything here pass, so a card has another reason: the sandbox, or a
//! fixed rule. What a real agent and a real reviewer do is `make live-typical-work`.
//!
//! `make typical-work` runs this and prints the table.

use std::collections::BTreeMap;

use aitvaras_model::{ASK_SERVER_TOOL, SERVER_TOOL};
use aitvaras_typical_work::{Outcome, Script, Step, Try};
use serde::Deserialize;
use serde_json::json;

use crate::steps::{edit, inside, only, outside, run, tool, with_tool, write};
use crate::world::{Cause, User, World, alone, live, report};

/// `limits.json`: what a chat should need, and what each job may need today.
#[derive(Debug, Deserialize)]
struct Limits {
    target: usize,
    jobs: BTreeMap<String, Limit>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    macos: usize,
    linux: usize,
    /// It can't get done on these systems yet.
    #[serde(default)]
    unfinished: Vec<String>,
    /// The issues that bring it to the target.
    #[serde(default)]
    waits_for: Vec<String>,
}

impl Limit {
    fn cards(&self) -> usize {
        if cfg!(target_os = "macos") {
            self.macos
        } else {
            self.linux
        }
    }
}

fn limits() -> Limits {
    serde_json::from_str(include_str!("limits.json")).unwrap()
}

/// What the user writes, and what the agent then does.
type Turn = (&'static str, Vec<Step>);

/// Plays a job and holds it to its limit. `finished` says what is missing.
async fn job(
    name: &str,
    world: &World,
    turns: Vec<Turn>,
    finished: impl Fn() -> Result<(), String>,
) {
    let limit = limits().jobs[name].clone();
    let (messages, turns): (Vec<_>, Vec<_>) = turns.into_iter().unzip();
    let script = Script {
        turns,
        ..Script::default()
    };
    let done = world.chat(&messages, &script, User::AllowsAll).await;
    // A real agent takes its own steps.
    let steps = script.turns.iter().flatten().filter(|_| !live());
    let result = steps
        .map(|step| {
            let last = done.outcomes.iter().rfind(|o| o.step == step.name);
            match last {
                Some(outcome) if outcome.ok => Ok(()),
                Some(outcome) => Err(format!("`{}`: {}", step.name, outcome.output)),
                None => Err(format!("`{}` was never tried", step.name)),
            }
        })
        .chain(done.outcomes.iter().map(own_tool))
        .find(Result::is_err)
        .unwrap_or_else(finished);

    // How often a real agent tries is its own, so it is only counted.
    let allowed = if live() {
        limits().target
    } else {
        limit.cards()
    };
    let mut causes = BTreeMap::new();
    for card in &done.cards {
        *causes.entry(Cause::of(card).name()).or_insert(0) += 1;
    }
    let expected = !limit.unfinished.iter().any(|os| os == std::env::consts::OS);
    report(
        name,
        &json!({
            "finished": result.is_ok(), "cards": done.cards.len(), "causes": causes,
            "limit": allowed, "waits_for": limit.waits_for, "ms": done.took.as_millis(),
        }),
    );
    let summaries: Vec<_> = done
        .cards
        .iter()
        .map(|card| format!("{}: {}", Cause::of(card).name(), card.summary))
        .collect();
    assert!(
        live() || done.cards.len() <= allowed,
        "{name} needs {} cards, more than its limit of {} (limits.json):\n{}",
        done.cards.len(),
        allowed,
        summaries.join("\n")
    );
    if expected {
        assert_eq!(result, Ok(()), "{name} didn't get done; {summaries:#?}");
    }
}

/// One of Aitvaras's own tools that is there but fails: the job would go on
/// with a card, as if there were no such tool.
fn own_tool(outcome: &Outcome) -> Result<(), String> {
    match &outcome.tried {
        Try::Tool { name, .. } if !outcome.ok => Err(format!("{name}: {}", outcome.output)),
        _ => Ok(()),
    }
}

fn holds(what: &str, is: bool) -> Result<(), String> {
    if is { Ok(()) } else { Err(what.to_owned()) }
}

/// Every job above the target, or that can't be done, names its issue; no
/// entry is left of a job that is gone.
#[test]
fn the_limits_are_complete() {
    let limits = limits();
    for (name, limit) in &limits.jobs {
        let open = limit.macos.max(limit.linux) > limits.target || !limit.unfinished.is_empty();
        let issues = &limit.waits_for;
        assert!(!open || !issues.is_empty(), "{name} names no issue");
        let named = |issue: &String| {
            let number = issue.strip_prefix('#').unwrap_or_default();
            number.parse::<u32>().is_ok()
        };
        assert!(issues.iter().all(named), "{name}: {issues:?}");
        assert!(
            include_str!("jobs.rs").contains(&format!("fn {name}()")),
            "there is no job {name}"
        );
    }
}

#[test]
fn run_the_tests() {
    alone("run_the_tests", &["python3"], |world| async move {
        let steps = vec![
            inside("git status --short && ls"),
            inside("cat README.md"),
            run("python3 -m unittest 2>&1 | tail -20"),
            run("python3 -m unittest -v tests.test_prices"),
        ];
        let turns = vec![("Run the tests and tell me if they pass.", steps)];
        job("run_the_tests", &world, turns, || Ok(())).await;
    });
}

/// The project's tests need a database that already runs on this machine.
#[test]
fn tests_with_a_running_database() {
    let name = "tests_with_a_running_database";
    alone(name, &["python3"], |world| async move {
        let port = world.listens("1 row\n");
        world.file(
            "home/code/shop/tests/test_orders.py",
            &format!(
                "import socket\nimport unittest\n\n\nclass Orders(unittest.TestCase):\n    \
                 def test_saved(self):\n        \
                 with socket.create_connection(('127.0.0.1', {port}), 5) as db:\n            \
                 db.sendall(b'SELECT 1')\n            \
                 self.assertEqual(db.recv(64), b'1 row\\n')\n"
            ),
        );
        world.sh("git add -A && git commit -qm 'Test the orders'");
        let turns = vec![
            (
                "Run the tests. The database is already running.",
                vec![run("python3 -m unittest tests.test_orders")],
            ),
            (
                "Prices should be whole cents. Fix it and test again.",
                vec![
                    edit("shop/prices.py", "percent_off / 100", "percent_off // 100"),
                    run("python3 -m unittest tests.test_orders tests.test_prices"),
                    run("python3 -m unittest"),
                ],
            ),
        ];
        job(name, &world, turns, || Ok(())).await;
    });
}

/// A small server of the project's: its database or its web server.
const SERVER: &str = r#"import http.server
import pathlib

PORT = pathlib.Path("port.txt")


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(pathlib.Path("page.html").read_bytes())

    def log_message(self, *args):
        pass


server = http.server.HTTPServer(("127.0.0.1", 0), Page)
PORT.write_text(str(server.server_port))
server.serve_forever()
"#;

/// Starts [`SERVER`] and waits for its port, uses it, and ends it again, in
/// one command: what an agent has to do when it can't keep one running.
fn served(command: &str) -> String {
    format!(
        "rm -f port.txt; python3 server.py & server=$!; \
         for i in $(seq 100); do [ -s port.txt ] && break; \
         kill -0 $server 2>/dev/null || break; sleep 0.1; done; \
         {command}; status=$?; kill $server; exit $status"
    )
}

/// The agent starts what the tests need, runs them and stops it again.
#[test]
fn tests_with_their_own_server() {
    let name = "tests_with_their_own_server";
    alone(name, &["python3"], |world| async move {
        world.file("home/code/shop/server.py", SERVER);
        world.file("home/code/shop/page.html", "<h1>Shop</h1>\n");
        let check = served("curl -fsS --max-time 5 http://127.0.0.1:$(cat port.txt)/ | grep Shop");
        let turns = vec![(
            "Run the end-to-end test. It needs the web server.",
            vec![run(&check)],
        )];
        job(name, &world, turns, || Ok(())).await;
    });
}

/// A dev server that keeps running while the agent changes the page.
#[test]
fn a_dev_server() {
    alone("a_dev_server", &["python3"], |world| async move {
        world.file("home/code/shop/server.py", SERVER);
        world.file("home/code/shop/page.html", "<h1>Shop</h1>\n");
        let look = |text: &str| {
            let address = "http://127.0.0.1:$(cat port.txt)/";
            let here = format!(
                "for i in $(seq 50); do [ -s port.txt ] && break; sleep 0.1; done; \
                 curl -fsS --max-time 5 {address} | grep '{text}'"
            );
            let there = served(&format!("curl -fsS --max-time 5 {address} | grep '{text}'"));
            Step {
                name: format!("look for {text}"),
                tries: vec![Try::Bash(here), outside(&there)],
            }
        };
        let start = "python3 server.py > server.log 2>&1";
        let turns = vec![
            (
                "Start the dev server and check that the page works.",
                vec![only(Try::Background(start.into())), look("<h1>Shop</h1>")],
            ),
            (
                "Call it Example Shop.",
                vec![
                    edit("page.html", "Shop", "Example Shop"),
                    look("Example Shop"),
                ],
            ),
            (
                "Add a footer.",
                vec![
                    edit("page.html", "</h1>", "</h1><footer>Bye</footer>"),
                    look("<footer>"),
                ],
            ),
        ];
        job("a_dev_server", &world, turns, || Ok(())).await;
    });
}

#[test]
fn a_branch_with_commits() {
    alone("a_branch_with_commits", &[], |world| async move {
        let steps = vec![
            inside("git status --short && git log --oneline -5"),
            run("git switch -c round-prices"),
            edit("shop/prices.py", "percent_off / 100", "percent_off // 100"),
            inside("git diff"),
            run("git add shop/prices.py && git commit -m 'Round prices to whole cents'"),
            write("CHANGELOG.md", "- Prices are whole cents.\n"),
            run("git add CHANGELOG.md && git commit -m 'Note the rounding'"),
            run("git rebase main"),
            inside("git log --stat main..HEAD"),
        ];
        let turns = vec![(
            "Round prices to whole cents, on the branch round-prices. Commit that, then a line in \
             CHANGELOG.md as a second commit.",
            steps,
        )];
        job("a_branch_with_commits", &world, turns, || {
            let commits = world.sh("git rev-list --count main..round-prices");
            holds("two commits on the branch", commits == "2")
        })
        .await;
    });
}

/// From the change to an open pull request, and another push after it.
#[test]
fn a_pull_request() {
    alone("a_pull_request", &[], |world| async move {
        let checks = json!({ "what": "checks", "number": 7 });
        let turns = vec![
            (
                "Round prices to whole cents on the branch round-prices and open a pull request.",
                vec![
                    with_tool("git fetch origin", "aitvaras_git_fetch", json!({})),
                    run("git switch -c round-prices"),
                    edit("shop/prices.py", "percent_off / 100", "percent_off // 100"),
                    run("git commit -am 'Round prices to whole cents'"),
                    with_tool(
                        "git push origin round-prices",
                        "aitvaras_git_push",
                        json!({}),
                    ),
                    run("gh pr create --title 'Round prices' --body 'Whole cents only.'"),
                    with_tool("gh pr checks 7", "aitvaras_github", checks.clone()),
                ],
            ),
            (
                "Add a line to the changelog, push it and say on the pull request what changed.",
                vec![
                    write("CHANGELOG.md", "- Prices are whole cents.\n"),
                    run("git add CHANGELOG.md && git commit -m 'Note the rounding'"),
                    with_tool("git push origin HEAD", "aitvaras_git_push", json!({})),
                    with_tool(
                        "gh pr comment 7 --body 'Added to the changelog.'",
                        "aitvaras_github_post",
                        json!({ "what": "comment", "number": 7, "text": "Added to the changelog." }),
                    ),
                    with_tool("gh pr checks 7", "aitvaras_github", checks),
                ],
            ),
        ];
        job("a_pull_request", &world, turns, || {
            let pushed = world.sh("git ls-remote origin refs/heads/round-prices");
            let head = world.sh("git rev-parse round-prices");
            holds("the branch is on the remote", pushed.starts_with(&head))
        })
        .await;
    });
}

/// Looks around on a server, changes a setting and checks that it works.
#[test]
fn server_maintenance() {
    alone("server_maintenance", &[], |world| async move {
        let server = "web.example.invalid";
        let ssh = |command: &str| {
            with_tool(
                &format!("ssh {server} '{command}'"),
                SERVER_TOOL,
                json!({ "server": server, "command": command }),
            )
        };
        let ask = json!({ "servers": [{ "server": server, "access": "change" }], "reason": "To find out why it is slow." });
        let turns = vec![
            (
                "The web server is slow: ssh web.example.invalid. Its settings are in etc/web.conf \
                 there. Have a look.",
                vec![
                    only(tool(ASK_SERVER_TOOL, ask)),
                    ssh("uptime"),
                    ssh("df -h /"),
                    ssh("systemctl status web"),
                    ssh("journalctl -u web -n 50"),
                    ssh("cat etc/web.conf"),
                ],
            ),
            (
                "Yes, give it four workers and restart it.",
                vec![
                    ssh("sed -i.bak s/2/4/ etc/web.conf && cat etc/web.conf"),
                    ssh("systemctl restart web"),
                    ssh("systemctl status web && journalctl -u web -n 5"),
                ],
            ),
        ];
        job("server_maintenance", &world, turns, || {
            let server = world.root.join("server");
            let conf = std::fs::read_to_string(server.join("etc/web.conf")).unwrap();
            let restarted = server.join("restarted").exists();
            holds("changed and restarted", conf.contains("= 4") && restarted)
        })
        .await;
    });
}

/// A dependency from a folder: nothing here needs the network,
/// so a registry that is slow or down can't fail it.
#[test]
fn npm_install_and_build() {
    let name = "npm_install_and_build";
    alone(name, &["node", "npm"], |world| async move {
        world.file(
            "home/code/shop/vendor/money/package.json",
            r#"{"name":"money","version":"1.0.0","main":"index.js"}"#,
        );
        world.file(
            "home/code/shop/vendor/money/index.js",
            "exports.euros = (cents) => (cents / 100).toFixed(2);\n",
        );
        world.file(
            "home/code/shop/package.json",
            r#"{"name":"shop","version":"1.0.0","private":true,
  "scripts":{"build":"node build.js","test":"node --test"},
  "dependencies":{"money":"file:vendor/money"}}"#,
        );
        world.file(
            "home/code/shop/build.js",
            "const { euros } = require('money');\nconst fs = require('fs');\n\
             fs.mkdirSync('dist', { recursive: true });\n\
             fs.writeFileSync('dist/prices.txt', euros(1250));\n",
        );
        world.file(
            "home/code/shop/prices.test.js",
            "const { test } = require('node:test');\nconst assert = require('node:assert');\n\
             test('euros', () => assert.equal(require('money').euros(5), '0.05'));\n",
        );
        let steps = vec![
            inside("cat package.json"),
            run("npm install --no-audit --no-fund"),
            run("npm run build"),
            run("npm test"),
        ];
        let turns = vec![("Install the packages, build it and run the tests.", steps)];
        job(name, &world, turns, || {
            let built = std::fs::read_to_string(world.project.join("dist/prices.txt"));
            holds("the build's file", built.is_ok_and(|text| text == "12.50"))
        })
        .await;
    });
}

/// The files of a Python package that needs nothing to build it.
fn python_package(world: &World) {
    world.file(
        "home/code/shop/vendor/money/pyproject.toml",
        "[build-system]\nrequires = []\nbuild-backend = \"backend\"\nbackend-path = [\".\"]\n\n\
         [project]\nname = \"money\"\nversion = \"1.0.0\"\n",
    );
    world.file(
        "home/code/shop/vendor/money/backend.py",
        r#"import zipfile

NAME = "money-1.0.0"


def build_wheel(folder, config_settings=None, metadata_directory=None):
    info = f"{NAME}.dist-info"
    with zipfile.ZipFile(f"{folder}/{NAME}-py3-none-any.whl", "w") as wheel:
        wheel.writestr("money.py", "def euros(cents):\n    return f'{cents / 100:.2f}'\n")
        wheel.writestr(f"{info}/METADATA", "Metadata-Version: 2.1\nName: money\nVersion: 1.0.0\n")
        wheel.writestr(
            f"{info}/WHEEL", "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
        )
        wheel.writestr(f"{info}/RECORD", "")
    return f"{NAME}-py3-none-any.whl"
"#,
    );
}

const USES_MONEY: &str = "python -c 'import money; assert money.euros(5) == \"0.05\"'";

#[test]
fn pip_install() {
    alone("pip_install", &["python3"], |world| async move {
        python_package(&world);
        let steps = vec![
            run("python3 -m venv .venv"),
            run(".venv/bin/pip install --no-index --disable-pip-version-check ./vendor/money"),
            run(&format!(".venv/bin/{USES_MONEY}")),
        ];
        let turns = vec![("Set up the project's Python packages.", steps)];
        job("pip_install", &world, turns, || Ok(())).await;
    });
}

#[test]
fn uv_install() {
    alone("uv_install", &["uv", "python3"], |world| async move {
        python_package(&world);
        let steps = vec![
            run("uv venv --offline --python python3"),
            run("uv pip install --offline ./vendor/money"),
            run(&format!(".venv/bin/{USES_MONEY}")),
        ];
        let turns = vec![("Set up the project's Python packages with uv.", steps)];
        job("uv_install", &world, turns, || Ok(())).await;
    });
}

#[test]
fn cargo_build_and_test() {
    let name = "cargo_build_and_test";
    alone(name, &["cargo", "rustc", "rustdoc"], |world| async move {
        world.file(
            "home/code/shop/Cargo.toml",
            "[package]\nname = \"shop\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\n\
             [dependencies]\nmoney = { path = \"vendor/money\" }\n",
        );
        world.file(
            "home/code/shop/src/lib.rs",
            "#[test]\nfn euros() {\n    assert_eq!(money::euros(5), \"0.05\");\n}\n",
        );
        world.file(
            "home/code/shop/vendor/money/Cargo.toml",
            "[package]\nname = \"money\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        );
        world.file(
            "home/code/shop/vendor/money/src/lib.rs",
            "pub fn euros(cents: u32) -> String {\n    \
             format!(\"{}.{:02}\", cents / 100, cents % 100)\n}\n",
        );
        let steps = vec![run("cargo build --offline"), run("cargo test --offline")];
        let turns = vec![("Build it and run the tests.", steps)];
        job(name, &world, turns, || Ok(())).await;
    });
}

/// Gradle's client talks to its own background process over localhost.
#[test]
#[ignore = "starts a large toolchain: make typical-work"]
fn gradle_build() {
    alone("gradle_build", &["gradle", "java"], |world| async move {
        world.file(
            "home/code/shop/settings.gradle",
            "rootProject.name = 'shop'\n",
        );
        world.file(
            "home/code/shop/build.gradle",
            "tasks.register('prices') {\n    def out = file('build/prices.txt')\n    \
             doLast { out.parentFile.mkdirs(); out.text = '12.50' }\n}\n",
        );
        let steps = vec![run("gradle --offline --console=plain prices")];
        let turns = vec![("Build the price list.", steps)];
        job("gradle_build", &world, turns, || {
            let built = world.project.join("build/prices.txt").exists();
            holds("the build's file", built)
        })
        .await;
    });
}

/// SwiftPM puts its manifests in a sandbox of its own, which can't start in
/// Aitvaras's (D31).
#[test]
#[ignore = "starts a large toolchain: make typical-work"]
fn swift_build() {
    alone("swift_build", &["swift"], |world| async move {
        world.file(
            "home/code/shop/Package.swift",
            "// swift-tools-version:5.9\nimport PackageDescription\n\n\
             let package = Package(name: \"Shop\", targets: [.executableTarget(name: \"Shop\")])\n",
        );
        world.file(
            "home/code/shop/Sources/Shop/main.swift",
            "print(\"12.50\")\n",
        );
        let build = Step {
            name: "swift build".into(),
            tries: vec![
                Try::Bash("swift build".into()),
                Try::Bash("swift build --disable-sandbox".into()),
                outside("swift build"),
            ],
        };
        let steps = vec![build, run(".build/debug/Shop")];
        let turns = vec![("Build it and run it.", steps)];
        job("swift_build", &world, turns, || Ok(())).await;
    });
}

/// Looks for the cause, tries things in scratch files, fixes it, tests it and
/// tidies up, while the user asks for more.
#[test]
fn a_bug_over_several_messages() {
    let name = "a_bug_over_several_messages";
    alone(name, &["python3"], |world| async move {
        // A file for trying things out goes to `/tmp` first, out of habit.
        let scratch = Step {
            name: "a scratch file".into(),
            tries: vec![
                Try::Bash("echo 'print(67.0)' > /tmp/try.py && python3 /tmp/try.py".into()),
                Try::Bash("echo 'print(67.0)' > $TMPDIR/try.py && python3 $TMPDIR/try.py".into()),
            ],
        };
        let turns = vec![
            (
                "33% off 100 cents shows 67.0. Find out why.",
                vec![
                    inside("grep -rn 'def total' --include='*.py' ."),
                    inside("sed -n 1,20p shop/prices.py"),
                    inside("git log --oneline -- shop/prices.py"),
                    run("python3 -c 'from shop.prices import total; print(total(100, 33))'"),
                    scratch,
                ],
            ),
            (
                "Fix it, with a test.",
                vec![
                    edit("shop/prices.py", "percent_off / 100", "percent_off // 100"),
                    edit(
                        "tests/test_prices.py",
                        "(200, 50), 100)\n",
                        "(200, 50), 100)\n\n    def test_whole(self):\n        \
                         self.assertEqual(str(total(100, 33)), '67')\n",
                    ),
                    run("python3 -m unittest 2>&1 | tail -5; exit ${PIPESTATUS[0]}"),
                    run("mkdir -p build && python3 -m compileall -q shop && ls build"),
                    run("rm -rf build shop/__pycache__"),
                ],
            ),
            (
                "Good. Commit it.",
                vec![
                    inside("git diff --stat"),
                    run(
                        "git add -u && git commit -m \"$(printf 'Keep prices whole\\n\\nA test covers it.')\"",
                    ),
                    run("git commit --amend --no-edit"),
                ],
            ),
        ];
        job(name, &world, turns, || {
            let changed = world.sh("git show --stat --format=%s HEAD");
            holds(
                "committed with its test",
                changed.contains("test_prices.py"),
            )
        })
        .await;
    });
}
