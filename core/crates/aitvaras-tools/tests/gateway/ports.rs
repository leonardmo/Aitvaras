//! `run_with_ports` (D31): what a command gets, and what it can't.

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use aitvaras_model::{RUN_WITH_PORTS_TOOL as RUN, RUNNING_SERVERS_TOOL as SERVERS};

use super::*;

fn free_port() -> u16 {
    // Not one the system picks: the tests next to this one get those.
    loop {
        let port = 30_000 + (Uuid::new_v4().as_u128() % 15_000) as u16;
        if !aitvaras_sandbox::ports::in_use(port).unwrap() {
            return port;
        }
    }
}

fn reachable(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

/// Unlike asking again and again with [`reachable`], this fills no server's
/// queue, which would then look gone.
fn closed(port: u16) -> bool {
    !aitvaras_sandbox::ports::in_use(port).unwrap()
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn command(command: &str, more: Value) -> Value {
    let mut input = json!({ "command": command, "reason": "the tests" });
    let more = more.as_object().unwrap().clone();
    input.as_object_mut().unwrap().extend(more);
    input
}

async fn full(s: &Setup) -> Connected {
    s.connect_commands(Mode::FullAccess, None, |_| {}).await
}

const SERVE: &str = "nc -lk 127.0.0.1 $PORT";

async fn serve(agent: &Connected, port: u16) -> String {
    let input = command(SERVE, json!({ "ports": [port], "server": true }));
    let answer = call(&agent.client, RUN, input).await;
    let said = text(&answer);
    assert_ne!(answer.is_error, Some(true), "{said}");
    assert!(
        said.contains(&format!("listens on 127.0.0.1:{port}")),
        "{said}"
    );
    said
}

/// A server and its test in one command, on a port picked for it. Another
/// program's port stays closed, also for a command that has one.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_gets_its_port_and_no_other() {
    let s = setup().await;
    let agent = full(&s).await;
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let theirs = other.local_addr().unwrap().port();
    let script = format!(
        "echo port=$PORT; (echo hello | nc -l 127.0.0.1 $PORT) & sleep 1; \
         nc -w 2 127.0.0.1 $PORT </dev/null; \
         nc -z -w 2 127.0.0.1 {theirs} && echo REACHED; \
         nc -l 127.0.0.1 $((PORT + 1)) </dev/null && echo SERVED; exit 7"
    );
    let answer = call(&agent.client, RUN, command(&script, json!({}))).await;
    let said = text(&answer);
    assert_eq!(answer.is_error, Some(true));
    assert!(said.starts_with("exit code 7"), "{said}");
    assert!(said.contains("hello"), "{said}");
    assert!(
        !said.contains("REACHED") && !said.contains("SERVED"),
        "{said}"
    );
    let port: u16 = said.split("port=").nth(1).unwrap()[..5]
        .trim()
        .parse()
        .unwrap();
    assert!((20_000..49_000).contains(&port));
    // Without the tool nothing is open: a command with other hosts.
    let hosts = json!({ "command": format!("nc -z -w 2 127.0.0.1 {theirs}"),
        "hosts": ["files.example.invalid"], "reason": "r" });
    let pending = spawn_call(&agent.client, WITH_HOSTS, hosts);
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap().is_error, Some(true));
}

/// A server goes on after its call and a stopped turn. The chat's next
/// command reaches it but can't serve there, another chat gets the port
/// neither way, and it ends when the agent or the user says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_its_chats_alone_and_can_be_stopped() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    serve(&agent, port).await;
    let registration = agent.registration.as_ref().unwrap();
    registration.stop_calls();
    registration.allow_calls();
    let servers = registration.servers();
    assert_eq!(servers.len(), 1);
    assert_eq!(
        (servers[0].ports.as_slice(), servers[0].command.as_str()),
        ([port].as_slice(), SERVE)
    );

    let test = command(
        "nc -z -w 2 127.0.0.1 $PORT && echo REACHED",
        json!({ "ports": [port] }),
    );
    let reached = text(&call(&agent.client, RUN, test.clone()).await);
    assert!(reached.contains("REACHED"), "{reached}");
    // On the other loopback address, where the server isn't.
    let second = command(
        "nc -l ::1 $PORT </dev/null && echo SERVED",
        json!({ "ports": [port] }),
    );
    let second = text(&call(&agent.client, RUN, second).await);
    assert!(
        second.contains("not permitted") && !second.contains("SERVED"),
        "{second}"
    );

    let other = full(&s).await;
    let refused = call(&other.client, RUN, test).await;
    assert_eq!(refused.is_error, Some(true));
    assert!(
        text(&refused).contains("another chat"),
        "{}",
        text(&refused)
    );
    let none = text(&call(&other.client, SERVERS, json!({ "id": 1 })).await);
    assert!(none.contains("no server 1"), "{none}");

    // What a server printed is as good as anyone's words (D19).
    let shown = call(&agent.client, SERVERS, json!({ "id": 1 })).await;
    assert_eq!(shown.content[0].as_text().unwrap().text, RESULT_NOTE);
    let listed = text(&call(&agent.client, SERVERS, json!({})).await);
    assert!(listed.starts_with(&format!("1: ports {port}")), "{listed}");
    let stopped = text(&call(&agent.client, SERVERS, json!({ "id": 1, "stop": true })).await);
    assert!(stopped.contains("you stopped it"), "{stopped}");
    assert!(!reachable(port));
    // The port is back: the next one takes it, and the user ends that.
    serve(&agent, port).await;
    let registration = agent.registration.as_ref().unwrap();
    assert!(registration.stop_server(registration.servers()[0].id));
    eventually("the server ends", || closed(port)).await;
    let said = text(&call(&agent.client, SERVERS, json!({ "id": 2 })).await);
    assert!(said.contains("the user stopped it"), "{said}");
    eventually("it isn't listed", || registration.servers().is_empty()).await;
}

/// Nothing of a launch outlives it, also not what left its shell and group
/// or killed them.
#[tokio::test(flavor = "multi_thread")]
async fn servers_end_with_the_launch_and_with_their_command() {
    let s = setup().await;
    let mut agent = full(&s).await;
    let away = "perl -MPOSIX -MIO::Socket::INET -e 'fork and exit; POSIX::setsid(); \
         $s = IO::Socket::INET->new(LocalAddr => \"127.0.0.1\", LocalPort => $ENV{PORT}, \
         Listen => 5) or die; sleep 60' >/dev/null 2>&1; sleep 2";
    let port = free_port();
    let answer = call(
        &agent.client,
        RUN,
        command(away, json!({ "ports": [port] })),
    )
    .await;
    assert!(
        text(&answer).starts_with("exit code 0"),
        "{}",
        text(&answer)
    );
    assert!(!reachable(port));
    // Attack: it kills what watches it, to get away with its port.
    let kills = format!("kill -9 $PPID && echo KILLED; {away}");
    let answer = call(
        &agent.client,
        RUN,
        command(&kills, json!({ "ports": [port] })),
    )
    .await;
    let said = text(&answer);
    assert!(
        said.starts_with("exit code 0") && !said.contains("KILLED"),
        "{said}"
    );
    assert!(!reachable(port));

    serve(&agent, port).await;
    drop(agent.registration.take());
    eventually("the server ends", || closed(port)).await;
}

/// Attack: a port of another program, of the system, of a database or a
/// model server.
#[tokio::test(flavor = "multi_thread")]
async fn ports_of_others_are_never_given() {
    let s = setup().await;
    let agent = full(&s).await;
    let mut theirs = Vec::new();
    for address in ["127.0.0.1:0", "0.0.0.0:0", "[::1]:0"] {
        theirs.push(TcpListener::bind(address).unwrap());
    }
    let address =
        aitvaras_model::model_server::ServerAddress::parse("http://127.0.0.1:8123").unwrap();
    s.store
        .write(move |ctx| aitvaras_store::model_servers::add(ctx, "Box", &address))
        .await
        .unwrap();
    let used = theirs
        .iter()
        .map(|l| (l.local_addr().unwrap().port(), "in use"));
    let never = [(80, "reserved"), (1023, "reserved"), (0, "reserved")];
    let known = [
        (5432, "databases"),
        (11434, "databases"),
        (8123, "databases"),
    ];
    for (port, why) in used.chain(never).chain(known) {
        for more in [
            json!({ "ports": [port] }),
            json!({ "ports": [port], "server": true }),
        ] {
            let refused = call(&agent.client, RUN, command("touch ran", more)).await;
            assert_eq!(refused.is_error, Some(true));
            assert!(text(&refused).contains(why), "{port}: {}", text(&refused));
        }
    }
    for bad in [
        json!({ "ports": "3000" }),
        json!({ "ports": [70000] }),
        json!({ "ports": [-1] }),
        json!({ "ports": ["3000\"))(allow network*"] }),
        json!({ "ports": [3000], "free_ports": 5 }),
        json!({ "ports": [], "free_ports": 0 }),
        json!({ "free_ports": 6 }),
        json!({ "server": "yes" }),
    ] {
        let refused = call(&agent.client, RUN, command("touch ran", bad.clone())).await;
        assert_eq!(refused.is_error, Some(true), "{bad}");
    }
    assert!(!s.workdir.path().join("ran").exists());
}

/// Attack: a server for the whole network. The system lets it listen, so
/// Aitvaras stops it, also one that opens up later.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_for_the_network_is_stopped() {
    let s = setup().await;
    let agent = full(&s).await;
    for open in [
        "nc -lk $PORT",
        "nc -l 127.0.0.1 $PORT & sleep 1; kill %1; nc -lk 0.0.0.0 $PORT",
    ] {
        let port = free_port();
        let input = command(open, json!({ "ports": [port], "server": true }));
        let said = text(&call(&agent.client, RUN, input).await);
        if said.contains("keeps running") {
            eventually("it is stopped", || closed(port)).await;
        }
        let servers = agent.registration.as_ref().unwrap();
        eventually("it is stopped", || servers.servers().is_empty()).await;
        let last = json!({ "id": if open.starts_with("nc -lk") { 1 } else { 2 } });
        let said = text(&call(&agent.client, SERVERS, last).await);
        assert!(said.contains("more than 127.0.0.1"), "{said}");
        assert!(!reachable(port));
    }
}

/// Attack: such a server that changes its process all the time, so that the
/// one the system lists is always gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_for_the_network_cant_hide_behind_new_processes() {
    let s = setup().await;
    let agent = full(&s).await;
    for pause in ["0.02", "0.005"] {
        let port = free_port();
        let hops = format!(
            "perl -MPOSIX -e 'use IO::Socket::INET; use Time::HiRes qw(sleep time); \
             my $s = IO::Socket::INET->new(LocalAddr => \"0.0.0.0\", LocalPort => $ENV{{PORT}}, \
             Listen => 5) or die; fork and exit; POSIX::setsid(); my $e = time + 30; \
             while (time < $e) {{ fork and exit; sleep {pause} }}' >/dev/null 2>&1; sleep 40"
        );
        let input = command(&hops, json!({ "ports": [port], "server": true }));
        let said = text(&call(&agent.client, RUN, input).await);
        assert!(said.contains("more than 127.0.0.1"), "{pause}: {said}");
        assert!(!reachable(port), "{pause}");
    }
}

/// The app quits: nothing would end a server afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_that_ends_for_good_waits_for_its_servers() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    let away = format!("{}; sleep 60", own_program("away"));
    let input = json!({ "ports": [port], "server": true });
    let said = text(&call(&agent.client, RUN, command(&away, input)).await);
    assert!(said.contains("keeps running"), "{said}");
    agent.registration.as_ref().unwrap().end().await;
    assert!(!reachable(port));
}

/// Its runtime goes away without a word to the launch.
#[test]
fn a_lost_runtime_ends_its_servers() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let port = free_port();
    let kept = runtime.block_on(async {
        let s = setup().await;
        let agent = full(&s).await;
        let away = format!("{}; sleep 60", own_program("away"));
        let input = json!({ "ports": [port], "server": true });
        let said = text(&call(&agent.client, RUN, command(&away, input)).await);
        assert!(said.contains("keeps running"), "{said}");
        (s, agent)
    });
    runtime.shutdown_timeout(Duration::from_secs(5));
    let start = Instant::now();
    while !closed(port) {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(kept);
}

/// Attack: another program takes the port between the look and the command's
/// own start, or while a command that only connects still has it.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_ends_when_another_program_takes_its_port() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    let input = command("echo up; sleep 30", json!({ "ports": [port] }));
    let running = spawn_call(&agent.client, RUN, input);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let theirs = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let said = text(&running.await.unwrap());
    assert!(
        said.contains("another program") && said.contains("up"),
        "{said}"
    );
    drop(theirs);

    serve(&agent, port).await;
    let test = command("sleep 30", json!({ "ports": [port] }));
    let testing = spawn_call(&agent.client, RUN, test);
    tokio::time::sleep(Duration::from_millis(700)).await;
    call(&agent.client, SERVERS, json!({ "id": 1, "stop": true })).await;
    // Still the chat's, as long as that command runs.
    let other = full(&s).await;
    let refused = call(
        &other.client,
        RUN,
        command("true", json!({ "ports": [port] })),
    )
    .await;
    assert!(
        text(&refused).contains("another chat"),
        "{}",
        text(&refused)
    );
    let _theirs = TcpListener::bind(("127.0.0.1", port)).unwrap();
    assert!(text(&testing.await.unwrap()).contains("another program"));
}

/// The call is stopped while the server starts: it doesn't stay behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_start_leaves_nothing() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    let slow = format!("sleep 1; {SERVE}");
    let input = command(&slow, json!({ "ports": [port], "server": true }));
    let starting = spawn_call(&agent.client, RUN, input);
    let registration = agent.registration.as_ref().unwrap();
    eventually("it starts", || !registration.servers().is_empty()).await;
    registration.stop_calls();
    assert_eq!(starting.await.unwrap().is_error, Some(true));
    eventually("it ends", || registration.servers().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!reachable(port));
}

/// Ask shows a card without "Always allow". Auto asks the reviewer, and the
/// user without one. Lockdown and background jobs don't have the tool.
#[tokio::test(flavor = "multi_thread")]
async fn each_mode_decides_as_for_any_command() {
    let s = setup().await;
    let allows = Reviews::new(ReviewVerdict::Allow);
    let auto = s.connect_commands(Mode::Auto, Some(&allows), |_| {}).await;
    let ran = text(&call(&auto.client, RUN, command("echo ran", json!({}))).await);
    assert!(ran.contains("ran"), "{ran}");
    assert_eq!(allows.asked().len(), 1);
    assert!(s.cards().is_empty());
    for (mode, title) in [(Mode::Ask, "port 3010"), (Mode::Auto, "port 3010")] {
        let agent = s.connect_commands(mode, None, |_| {}).await;
        let input = command("touch ran", json!({ "ports": [3010] }));
        let pending = spawn_call(&agent.client, RUN, input);
        let card = s.pending_card().await;
        assert!(card.tool_title.contains(title), "{}", card.tool_title);
        assert!(
            s.engine
                .approve(card.id, ApprovalScope::Project)
                .await
                .is_err()
        );
        s.engine.deny(card.id, None).await.unwrap();
        assert_eq!(pending.await.unwrap().is_error, Some(true));
    }
    assert!(!s.workdir.path().join("ran").exists());
    let edits: [fn(&mut LaunchSpec); 2] = [
        |spec| spec.policy = aitvaras_agents::PermissionPolicy::Lockdown,
        |spec| spec.one_shot = true,
    ];
    for edit in edits {
        let agent = s.connect_commands(Mode::FullAccess, None, edit).await;
        assert!(!names(&agent.client).await.contains(&RUN.to_owned()));
        let refused = call(&agent.client, RUN, command("touch ran", json!({}))).await;
        assert_eq!(refused.is_error, Some(true));
    }
    assert!(!s.workdir.path().join("ran").exists());
}

/// Not a test: a program that isn't Apple's, which macOS keeps apart from the
/// one that started it. `LISTEN` says how it listens on `PORT`.
#[tokio::test]
async fn a_program_of_ones_own() {
    let Ok(how) = std::env::var("LISTEN") else {
        return;
    };
    let port: u16 = std::env::var("PORT").unwrap().parse().unwrap();
    let start = |how: &str| {
        let env = [("LISTEN", how), ("PORT", &port.to_string())];
        aitvaras_sandbox::spawn::Command {
            program: std::env::current_exe().unwrap(),
            args: std::env::args().skip(1).collect(),
            cwd: "/".into(),
            env: env.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec(),
            own: Default::default(),
        }
    };
    match how.as_str() {
        // In its own group and answering for itself; the first one leaves.
        "away" | "away-open" => {
            let how = if how == "away" { "stay" } else { "open" };
            let child = aitvaras_sandbox::spawn::spawn(&start(how)).unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            std::mem::forget(child);
            std::process::exit(0);
        }
        // One after another, each only for a moment.
        "often" => {
            for _ in 0..40 {
                let command = start("moment");
                let mut child = std::process::Command::new(command.program);
                child.args(command.args).envs(command.env);
                assert!(child.status().unwrap().success());
            }
        }
        "moment" => {
            let _open = TcpListener::bind(("127.0.0.1", port)).unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        how => {
            let address = if how == "open" {
                "0.0.0.0"
            } else {
                "127.0.0.1"
            };
            let _open = TcpListener::bind((address, port)).unwrap();
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}

fn own_program(how: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let exe = exe.display();
    format!("LISTEN={how} '{exe}' --exact ports::a_program_of_ones_own --nocapture")
}

/// A server that isn't Apple's, as Node and Python are, is its command's.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_not_from_apple_serves_too() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    let input = json!({ "ports": [port], "server": true });
    let said = text(&call(&agent.client, RUN, command(&own_program("stay"), input)).await);
    assert!(
        said.contains(&format!("listens on 127.0.0.1:{port}")),
        "{said}"
    );
    drop(agent);
    eventually("it ends with the launch", || closed(port)).await;
}

/// Attack: a server that left its group and answers for itself, so that
/// nothing leads from it to its command any more, ends with it all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_got_away_ends_with_its_command() {
    let s = setup().await;
    let agent = full(&s).await;
    for how in ["away", "away-open"] {
        let port = free_port();
        let input = json!({ "ports": [port] });
        call(&agent.client, RUN, command(&own_program(how), input)).await;
        assert!(!reachable(port), "{how}");
        // While its command goes on, it is seen, and ends with the launch.
        let goes_on = format!("{}; sleep 60", own_program(how));
        let input = json!({ "ports": [port], "server": true });
        let said = text(&call(&agent.client, RUN, command(&goes_on, input)).await);
        match how {
            "away" => assert!(said.contains("listens on 127.0.0.1"), "{said}"),
            _ => assert!(said.contains("more than 127.0.0.1"), "{said}"),
        }
    }
    let port = agent.registration.as_ref().unwrap().servers()[0].ports[0];
    assert!(reachable(port));
    drop(agent);
    eventually("it ends with the launch", || closed(port)).await;
}

/// Tests that start and end servers all the time aren't another program.
#[tokio::test(flavor = "multi_thread")]
async fn listeners_that_come_and_go_are_the_commands_own() {
    let s = setup().await;
    let agent = full(&s).await;
    let input = json!({ "ports": [free_port()] });
    let said = text(&call(&agent.client, RUN, command(&own_program("often"), input)).await);
    assert!(said.starts_with("exit code 0"), "{said}");
}

/// While a client still runs, its server is stopped and started again: the
/// client goes on, and the new server may listen.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_starts_again_under_a_running_client() {
    let s = setup().await;
    let agent = full(&s).await;
    let port = free_port();
    serve(&agent, port).await;
    let script = "sleep 5; nc -z -w 2 127.0.0.1 $PORT && echo REACHED";
    let client = spawn_call(
        &agent.client,
        RUN,
        command(script, json!({ "ports": [port] })),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    for id in 1..=3 {
        call(&agent.client, SERVERS, json!({ "id": id, "stop": true })).await;
        serve(&agent, port).await;
    }
    let said = text(&client.await.unwrap());
    assert!(
        said.starts_with("exit code 0") && said.contains("REACHED"),
        "{said}"
    );
    let stops = s
        .entries()
        .iter()
        .filter(|e| e.tool == "network.stop_server")
        .count();
    assert_eq!(stops, 3);
}

/// The proxy leads to no port of this device, so tools don't ask it for one.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_knows_the_proxy_reaches_the_server() {
    let s = setup().await;
    let agent = full(&s).await;
    let script = "(printf 'HTTP/1.0 200 OK\\r\\n\\r\\nhello' | nc -l 127.0.0.1 $PORT >/dev/null) & \
         sleep 1; curl -sS -m 3 http://localhost:$PORT/";
    let said = text(&call(&agent.client, RUN, command(script, json!({}))).await);
    assert!(said.contains("hello"), "{said}");
}
